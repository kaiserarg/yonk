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
    /// A C# entity's other names; `None` in any other language.
    pub cs: Option<CsName>,
}

/// The names of a C# entity, which its key does not end in.
#[derive(Debug, Clone)]
pub(crate) struct CsName {
    /// The identifier its uses spell: `Box<>` -> `Box`, `static Box` and
    /// `~Box` -> `Box`, `IShape%2EName` -> `Name`.
    pub word: String,
    /// The display name without the block namespaces around it:
    /// `namespace N/C.m` -> `C.m`.
    pub plain: String,
}

impl CsName {
    fn new(key: &str, display: &str) -> Self {
        let mut plain = display;
        while let Some((block, rest)) = plain.split_once('/') {
            if !block.starts_with("namespace ") {
                break;
            }
            plain = rest;
        }
        let last = unnumbered(crate::show::last_part(key));
        let word = if last.contains("operator ") || last.starts_with("extension") {
            last
        } else {
            let last = last.rsplit("%2E").next().unwrap_or(last);
            let last = last.strip_prefix("static ").unwrap_or(last);
            let last = last.strip_prefix('~').unwrap_or(last);
            last.split('<').next().unwrap_or(last)
        };
        CsName {
            word: word.to_string(),
            plain: plain.to_string(),
        }
    }
}

impl Item {
    /// The name to print where the key is: a C# key and one of a
    /// TS/JS type's member have their dots escaped.
    pub(crate) fn printed(&self) -> &str {
        match self.cs {
            Some(_) => &self.display,
            None if matches!(self.label, "field" | "member" | "method") => &self.display,
            None => &self.name,
        }
    }

    /// The identifier that a use of this entity spells.
    pub(crate) fn word(&self) -> &str {
        match &self.cs {
            Some(cs) => &cs.word,
            None => crate::show::last_part(&self.name),
        }
    }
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
    // Braces that member's header left open, if it is split itself (a Rust
    // method into its match's arms, a Java nested type).
    let mut pending = 0;
    for (i, e) in entities.iter().enumerate() {
        match e.kind {
            EntityKind::Interstitial => continue,
            EntityKind::Method => {
                if let Some(c) = open {
                    let class = &mut out[c];
                    if let Some(short) = child_of(&class.name, &e.name) {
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
                        // The members this one is nested in, nearest first:
                        // `run` for an arm `run.Cmd::A`, `B.C` and `B` for
                        // `B.C.m`. Of a repeated name, only the latest.
                        let mut chain = Vec::new();
                        if nests_deep(lang) && short.contains('.') {
                            let mut inner = short;
                            for (k, m) in class.members.iter().enumerate().rev() {
                                if child_of(&m.short, inner).is_some() {
                                    chain.push(k);
                                    inner = &m.short;
                                }
                            }
                        }
                        if chain.is_empty() {
                            let split = nests_deep(lang) && opens(e, entities.get(i + 1));
                            // Java's empty nested type ends before its closer.
                            let empty = lang.name() == "java"
                                && src
                                    .get(e.span.clone())
                                    .is_some_and(|t| t.trim_end().ends_with('{'));
                            pending = if split || empty {
                                header_braces(lang, EntityKind::Method)
                            } else {
                                0
                            };
                            chain.push(class.members.len());
                        }
                        class.members.push(member);
                        let ends = closers(entities.get(i + 1), src, lang);
                        let end_of = |braces: usize| {
                            let end = braces.checked_sub(1).and_then(|k| ends.get(k));
                            end.map_or(e.span.end, |&end| end.max(e.span.end))
                        };
                        for k in chain {
                            if let Some(m) = class.members.get_mut(k) {
                                extend(m, end_of(pending), src, index);
                            }
                        }
                        let end = end_of(pending + header_braces(lang, class.kind));
                        extend(class, end.max(end_of(pending)), src, index);
                        continue;
                    }
                }
                open = None;
                out.push(item(lang, e, &e.name, src, index));
            }
            EntityKind::Class => {
                out.push(item(lang, e, &e.name, src, index));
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
                // A Go or Rust type, or a Rust function, split into members
                // (fields, variants, a match's arms) has one right after it.
                out.push(item(lang, e, &e.name, src, index));
                let container = matches!(kind, EntityKind::Type | EntityKind::Function);
                let next = entities.get(i + 1);
                // A Go method `T.M` right after `type T int` isn't one.
                let split = if lang.name() == "go" {
                    next.is_some_and(|n| {
                        n.kind == EntityKind::Type && go_member(out.last(), &n.name).is_some()
                    })
                } else {
                    opens(e, next)
                };
                open = (container && split).then(|| out.len() - 1);
            }
        }
    }
    out
}

/// `name` without the `#n` the parser numbers a repeated key with. A private
/// TS/JS member (`#x`) keeps its name.
fn unnumbered(name: &str) -> &str {
    match name.rsplit_once('#') {
        Some((base, n))
            if !base.is_empty() && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) =>
        {
            base
        }
        _ => name,
    }
}

/// The part of `name` after `parent.`, if it is a member of `parent`. The
/// members of a repeated container `Foo#2` are keyed `Foo.x`.
fn child_of<'a>(parent: &str, name: &'a str) -> Option<&'a str> {
    name.strip_prefix(unnumbered(parent))?.strip_prefix('.')
}

/// Whether `header` is split: its first member comes right after it.
fn opens(header: &Entity, next: Option<&Entity>) -> bool {
    next.is_some_and(|n| n.kind == EntityKind::Method && child_of(&header.name, &n.name).is_some())
}

/// Whether the parser splits a member of a class again (`Outer.Inner.m`).
fn nests_deep(lang: Language) -> bool {
    matches!(lang.name(), "java" | "python" | "rust" | "csharp")
}

/// Braces the header of a split container of `kind` leaves open. A Rust
/// function split into arms opens its body and the match.
fn header_braces(lang: Language, kind: EntityKind) -> usize {
    match (lang.name(), kind) {
        ("python", _) => 0,
        ("rust", EntityKind::Function | EntityKind::Method) => 2,
        _ => 1,
    }
}

/// Whether `name` is a member (`Some(Some(member))`) or the closing brace
/// (`Some(None)`) of the Go struct or interface `open`, split as `T`,
/// `T.member`... `T }`.
fn go_member<'a>(open: Option<&Item>, name: &'a str) -> Option<Option<&'a str>> {
    let open = open.filter(|o| o.kind == EntityKind::Type)?;
    match name.strip_prefix(unnumbered(&open.name))? {
        rest if unnumbered(rest) == " }" => Some(None),
        rest => rest.strip_prefix('.').map(Some),
    }
}

/// Line ends of the braces that `next` (the interstitial after a member)
/// closes but didn't open, innermost first. Braces in comments, strings and
/// character literals don't count.
fn closers(next: Option<&Entity>, src: &str, lang: Language) -> Vec<usize> {
    let mut ends = Vec::new();
    if lang.name() == "python" {
        return ends;
    }
    let Some(next) = next.filter(|n| n.kind == EntityKind::Interstitial) else {
        return ends;
    };
    let text = src.get(next.span.clone()).unwrap_or("");
    let b = text.as_bytes();
    let (rust, java) = (lang.name() == "rust", lang.name() == "java");
    // Depth relative to the start, and the lowest seen.
    let (mut depth, mut low) = (0i64, 0i64);
    // The depth inside each open `${` of a JS template string.
    let mut templates: Vec<i64> = Vec::new();
    let mut i = 0;
    while let Some(&c) = b.get(i) {
        // Set where a template string's text starts or resumes.
        let mut template = None;
        i = match c {
            b'/' if b.get(i + 1) == Some(&b'/') => line_end(b, i),
            b'/' if b.get(i + 1) == Some(&b'*') => comment_end(b, i, rust),
            b'"' if java && text[i..].starts_with("\"\"\"") => text_block_end(b, i),
            b'\'' if rust => char_end(text, i),
            b'"' | b'\'' => quote_end(b, i, rust),
            b'r' if rust => raw_string_end(text, i).unwrap_or(i + 1),
            b'`' if !rust && !java => {
                template = Some(i + 1);
                i + 1
            }
            b'{' => {
                depth += 1;
                i + 1
            }
            b'}' if templates.last() == Some(&depth) => {
                templates.pop();
                template = Some(i + 1);
                i + 1
            }
            b'}' => {
                depth -= 1;
                if depth < low {
                    low = depth;
                    ends.push(next.span.start + line_end(b, i));
                }
                i + 1
            }
            _ => i + 1,
        };
        if let Some(from) = template {
            let (end, code) = template_end(b, from);
            if code {
                templates.push(depth);
            }
            i = end;
        }
    }
    ends
}

/// Just past the line holding byte `i`, its newline included.
fn line_end(b: &[u8], i: usize) -> usize {
    let rest = b.get(i..).unwrap_or_default();
    i + rest
        .iter()
        .position(|&c| c == b'\n')
        .map_or(rest.len(), |n| n + 1)
}

/// Just past the block comment opened at `i`; Rust's `nest`.
fn comment_end(b: &[u8], mut i: usize, nest: bool) -> usize {
    let mut depth = 0;
    while i < b.len() {
        match b.get(i..i + 2) {
            Some(b"/*") if nest || depth == 0 => {
                depth += 1;
                i += 2;
            }
            Some(b"*/") => {
                depth -= 1;
                i += 2;
                if depth == 0 {
                    return i;
                }
            }
            _ => i += 1,
        }
    }
    i
}

/// Just past the string or character opened by the quote at `i`. Unless
/// `multiline`, one left open stops at its line's end.
fn quote_end(b: &[u8], i: usize, multiline: bool) -> usize {
    let quote = b.get(i);
    let mut i = i + 1;
    while let Some(c) = b.get(i) {
        match c {
            b'\\' if b.get(i + 1..i + 3) == Some(b"\r\n") => i += 3,
            b'\\' => i += 2,
            b'\n' if !multiline => return i,
            _ if Some(c) == quote => return i + 1,
            _ => i += 1,
        }
    }
    b.len()
}

/// Just past the Java text block (`"""`) opened at `i`.
fn text_block_end(b: &[u8], i: usize) -> usize {
    let mut i = i + 3;
    while i < b.len() {
        match b.get(i..i + 3) {
            Some(b"\"\"\"") => return i + 3,
            _ if b.get(i) == Some(&b'\\') => i += 2,
            _ => i += 1,
        }
    }
    b.len()
}

/// Just past the Rust character literal at the quote `i`, or past the quote
/// alone if it starts a lifetime.
fn char_end(text: &str, i: usize) -> usize {
    let rest = &text[i + 1..];
    match rest.chars().next() {
        Some('\\') => quote_end(text.as_bytes(), i, false),
        Some(c) if rest[c.len_utf8()..].starts_with('\'') => i + c.len_utf8() + 2,
        _ => i + 1,
    }
}

/// Just past the Rust raw string whose `r` is at `i`, if there is one.
fn raw_string_end(text: &str, i: usize) -> Option<usize> {
    let b = text.as_bytes();
    let before = i.checked_sub(1).and_then(|p| b.get(p));
    if before.is_some_and(|c| (c.is_ascii_alphanumeric() && !b"bc".contains(c)) || *c == b'_') {
        return None;
    }
    let rest = &text[i + 1..];
    let hashes = rest.len() - rest.trim_start_matches('#').len();
    let body = rest[hashes..].strip_prefix('"')?;
    let close = format!("\"{}", "#".repeat(hashes));
    let end = body.find(&close).map_or(body.len(), |n| n + close.len());
    Some(i + 1 + hashes + 1 + end)
}

/// Where a JS template string's text, read from `i`, stops, and whether that
/// is at the code of a `${` (else past the closing backquote).
fn template_end(b: &[u8], mut i: usize) -> (usize, bool) {
    while let Some(c) = b.get(i) {
        match c {
            b'\\' => i += 2,
            b'`' => return (i + 1, false),
            b'$' if b.get(i + 1) == Some(&b'{') => return (i + 2, true),
            _ => i += 1,
        }
    }
    (b.len(), false)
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
        cs: None,
    };
    display(lang, &mut item);
    if lang.name() == "csharp" {
        item.cs = Some(CsName::new(&item.name, &item.display));
    }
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
            "type I 3-6\n  type io.Reader 4-4\n  type M 5-5\ntype E 8-9\n"
        );
    }

    /// A repeated container is keyed `Foo#2`, its members still `Foo.g`:
    /// they belong to the second one, not to the top level.
    #[test]
    fn members_of_a_repeated_container_nest_under_it() {
        for (path, src, want) in [
            (
                "a.rs",
                "impl Foo {\n    fn f() {}\n}\n\nimpl Foo {\n    fn g() {}\n}\n",
                "class Foo 1-3\n  method f 2-2\nclass Foo#2 5-7\n  method g 6-6\n",
            ),
            (
                "a.ts",
                "interface A {\n  x: number;\n}\ninterface A {\n  y: number;\n}\n",
                "interface A 1-3\n  field x 2-2\ninterface A#2 4-6\n  field y 5-5\n",
            ),
            (
                "a.py",
                "class A:\n    x = 1\n\nclass A:\n    class B:\n        y = 1\n    class B:\n        z = 1\n",
                "class A 1-2\n  method x 2-2\nclass A#2 4-8\n  method B 5-6\n  method B.y 6-6\n  method B#2 7-8\n  method B.z 8-8\n",
            ),
            (
                "a.go",
                "package p\n\ntype T struct {\n\tx int\n}\n\ntype T struct {\n\ty int\n}\n\nfunc (t T) M() {}\n",
                "type T 3-5\n  type x 4-4\ntype T#2 7-9\n  type y 8-8\nmethod T.M 11-11\n",
            ),
        ] {
            assert_eq!(render(path, src), want, "{path}");
        }
    }

    /// Braces in comments and strings are text, not structure.
    #[test]
    fn braces_in_comments_do_not_change_nesting() {
        for (path, src, want) in [
            (
                "a.rs",
                "/// }\nenum E {\n    A,\n    // }\n}\n",
                "type E 1-5\n  method A 3-3\n",
            ),
            (
                "a.rs",
                "fn run(c: C) {\n    match c {\n        C::A => {}\n        // } '\n    }\n    f('}', \"}\", r#\"}\"}\"#, b'\\'');\n    g::<'static>(/* } /* } */ } */);\n}\n",
                "fn run 1-8\n  method C::A 3-3\n",
            ),
            (
                "a.go",
                "package p\n\n// }\ntype T struct {\n\tx int\n}\n\n// {\ntype U int\n\nfunc (u U) M() {}\n",
                "type T 3-6\n  type x 5-5\ntype U 8-9\nmethod U.M 11-11\n",
            ),
            (
                "a.ts",
                "class A {\n  f = 1;\n  static { g(`}${h(\"}\")}}`); }\n  /* } */\n}\n",
                "class A 1-5\n  method f 2-2\n",
            ),
            (
                "A.java",
                "class A {\n  int f;\n  static { g(\"\"\"\n    }\"\n    \"\"\", '}'); }\n}\n",
                "class A 1-6\n  method f 2-2\n",
            ),
        ] {
            assert_eq!(render(path, src), want, "{path}");
        }
    }

    /// A last member that is split itself leaves two closers or more: each
    /// container runs to its own.
    #[test]
    fn a_split_last_member_and_its_owner_end_at_their_own_closers() {
        for (path, src, want) in [
            (
                "a.rs",
                "impl A {\n    fn run(c: C) {\n        match c {\n            C::A => {}\n        }\n    }\n}\n",
                "class A 1-7\n  method run 2-6\n  method run.C::A 4-4\n",
            ),
            (
                "A.java",
                "class A {\n  class B {\n    int x;\n  }\n}\n",
                "class A 1-5\n  method B 2-4\n  method B.x 3-3\n",
            ),
            (
                "A.java",
                "class A {\n  class B {\n  }\n  class C {\n  }\n}\n",
                "class A 1-6\n  method B 2-3\n  method C 4-5\n",
            ),
            (
                "a.py",
                "class A:\n    class B:\n        class C:\n            def m(self):\n                return 1\n",
                "class A 1-5\n  method B 2-5\n  method B.C 3-5\n  method B.C.m 4-5\n",
            ),
        ] {
            assert_eq!(render(path, src), want, "{path}");
        }
    }

    /// The closer is the container's own: not the enclosing block's, and
    /// not missed behind a comment.
    #[test]
    fn a_class_ends_at_its_own_closer() {
        for (path, src, want) in [
            (
                "a.ts",
                "if (x) {\n  class A {}\n}\n",
                "class if (x)/A 2-2\n",
            ),
            (
                "a.ts",
                "if (x) {\n  class A {\n    m() {}\n  }\n}\n",
                "class if (x)/A 2-4\n  method m 3-3\n",
            ),
            (
                "a.ts",
                "class A {\n  m() {}\n  // later\n}\n",
                "class A 1-4\n  method m 2-2\n",
            ),
        ] {
            assert_eq!(render(path, src), want, "{path}");
        }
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

/// Property tests: a random file is rendered in every language together with
/// the outline it must get.
#[cfg(test)]
mod property {
    use super::*;
    use proptest::{
        prelude::*,
        sample::Index,
        test_runner::{Config, RngSeed, TestRunner},
    };
    use std::collections::BTreeMap;

    /// At least 256 cases, each in all six file types; a larger
    /// `PROPTEST_CASES` raises it.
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

    const EXTS: [&str; 7] = ["ts", "js", "py", "go", "java", "rs", "cs"];

    /// One definition, before a language gives it a form.
    #[derive(Debug, Clone)]
    struct Def {
        /// Picks the form (class, function, field...).
        shape: u8,
        /// Comment or decorator above it.
        lead: u8,
        /// What its body or value holds.
        text: u8,
        /// Signature over several lines.
        wide: bool,
        /// Blank line after it.
        gap: bool,
        /// Reuse the name of the container before it.
        again: bool,
        /// What stands between its last member and its closer.
        tail: u8,
        parts: Vec<Def>,
    }

    fn def(depth: usize) -> BoxedStrategy<Def> {
        let parts = if depth == 0 {
            Just(Vec::new()).boxed()
        } else {
            prop::collection::vec(def(depth - 1), 0..4).boxed()
        };
        let flags = (any::<bool>(), any::<bool>(), prop::bool::weighted(0.3));
        (0u8..60, 0u8..6, 0u8..60, flags, 0u8..6, parts)
            .prop_map(|(shape, lead, text, (wide, gap, again), tail, parts)| Def {
                shape,
                lead,
                text,
                wide,
                gap,
                again,
                tail,
                parts,
            })
            .boxed()
    }

    fn defs() -> impl Strategy<Value = Vec<Def>> {
        prop::collection::vec(def(3), 1..6)
    }

    /// An outline line that must be there. `top`: not a member.
    #[derive(Debug, Clone, PartialEq)]
    struct Want {
        label: String,
        name: String,
        start: usize,
        end: usize,
        top: bool,
    }

    /// Text that would mislead a scan for brackets or quotes.
    const NOISE: [&str; 5] = ["plain", "} close", "{ open {", "\" quote }", "it's ({["];

    struct Page {
        ext: &'static str,
        text: String,
        /// Lines written so far.
        line: usize,
        want: Vec<Want>,
        /// Names of the containers so far, per owner.
        containers: BTreeMap<String, Vec<String>>,
        serial: usize,
        /// Inside a definition that is listed whole.
        whole: usize,
        /// Names a Go method may take as its receiver, by declaration.
        types: Vec<String>,
        /// How often each shape was written.
        seen: BTreeMap<&'static str, u32>,
    }

    fn page(ext: &'static str, defs: &[Def]) -> Page {
        let mut p = Page {
            ext,
            text: String::new(),
            line: 0,
            want: Vec::new(),
            containers: BTreeMap::new(),
            serial: 0,
            whole: 0,
            types: Vec::new(),
            seen: BTreeMap::new(),
        };
        match ext {
            "go" => {
                p.put(0, "package p");
                p.put(0, "");
                // Named up front, so a method can come before its type.
                p.types = defs
                    .iter()
                    .enumerate()
                    .filter(|(_, d)| matches!(d.shape % 7, 1..=3))
                    .map(|(k, _)| format!("T{k}"))
                    .collect();
            }
            "java" => {
                let at = p.begin("const", "package", true);
                p.put(0, "package p;");
                p.finish(at);
            }
            _ => {}
        }
        if ext == "cs" {
            let at = p.begin("const", "namespace", true);
            p.put(0, "namespace P;");
            p.finish(at);
        }
        for (k, d) in defs.iter().enumerate() {
            match ext {
                "ts" | "js" => p.ecma(d),
                "py" => p.python(d, 0, "", false),
                "go" => p.go(d, k),
                "java" => p.java(d),
                "cs" => p.csharp(d),
                _ => p.rust(d),
            }
            p.gap(d);
        }
        p
    }

    impl Page {
        fn put(&mut self, indent: usize, s: &str) {
            if !s.is_empty() {
                self.text.push_str(&"    ".repeat(indent));
                self.text.push_str(s);
            }
            self.text.push('\n');
            self.line += 1;
        }

        fn mark(&mut self, shape: &'static str) {
            *self.seen.entry(shape).or_default() += 1;
        }

        fn gap(&mut self, d: &Def) {
            if d.gap {
                self.put(0, "");
            }
        }

        fn fresh(&mut self) -> String {
            self.serial += 1;
            format!("n{}", self.serial)
        }

        /// A container's name: a new one, or the last one of `owner` again.
        fn container(&mut self, d: &Def, owner: &str) -> String {
            let last = self.containers.get(owner).and_then(|c| c.last()).cloned();
            let name = match last.filter(|_| d.again) {
                Some(last) => {
                    self.mark("repeated container");
                    last
                }
                None => self.fresh(),
            };
            let names = self.containers.entry(owner.to_string()).or_default();
            names.push(name.clone());
            name
        }

        /// The definition starts on the next line.
        fn begin(&mut self, label: &str, name: &str, top: bool) -> Option<usize> {
            if self.whole > 0 {
                return None;
            }
            self.want.push(Want {
                label: label.to_string(),
                name: name.to_string(),
                start: self.line + 1,
                end: 0,
                top,
            });
            Some(self.want.len() - 1)
        }

        /// The definition ended on the last line written.
        fn finish(&mut self, at: Option<usize>) {
            if let Some(w) = at.and_then(|at| self.want.get_mut(at)) {
                w.end = self.line;
            }
        }

        fn comment(&mut self, indent: usize, k: u8, block: bool) {
            let noise = NOISE[usize::from(k) % NOISE.len()];
            if noise.contains(['{', '}']) {
                self.mark("bracket in comment");
            }
            let s = match self.ext {
                "py" => format!("# {noise}"),
                _ if block => format!("/* {noise} */"),
                "rs" if k % 2 == 0 => format!("/// {noise}"),
                _ => format!("// {noise}"),
            };
            self.put(indent, &s);
        }

        /// What stands above a definition, then its start: an attached
        /// comment or decorator is its first line, a comment followed by a
        /// blank line isn't. `bare`: no comment fits here.
        fn lead(
            &mut self,
            d: &Def,
            indent: usize,
            (label, name, top): (&str, &str, bool),
            decorate: bool,
            bare: bool,
        ) -> Option<usize> {
            if d.lead == 3 && !bare {
                self.comment(indent, d.text, false);
                self.put(0, "");
                self.mark("detached comment");
            }
            let at = self.begin(label, name, top);
            if matches!(d.lead, 2 | 5) && !bare {
                self.comment(indent, d.text, d.tail % 2 == 1);
                self.mark("attached comment");
            }
            if matches!(d.lead, 4 | 5) && decorate {
                self.put(
                    indent,
                    match self.ext {
                        "java" => "@Dec(\"}\")",
                        "cs" => "[Dec(\"}\")]",
                        "rs" => "#[doc = \"{\"]",
                        _ => "@dec(\"}{{\")",
                    },
                );
                self.mark("decorator");
            }
            at
        }

        /// Statements of a body.
        fn body(&mut self, indent: usize, k: u8) {
            let k = usize::from(k) % 5;
            if k == 1 || k >= 3 {
                self.mark("brace in string");
            }
            let lines: &[&str] = match (self.ext, k) {
                ("py", 0) => &["pass"],
                ("py", 1) => &["s = \"}{{\"", "return s"],
                ("py", 2) => &["# } \"", "return 1"],
                ("py", 3) => &["if a:", "    b('{')"],
                ("py", _) => &["return \"\"\"{", "}}\"\"\""],
                (_, 0) => &[],
                (_, 2) => &["// } \"", "f();"],
                ("go", 1) => &["s := \"}{{\"", "_ = s"],
                ("go", 3) => &["if a {", "    b(`{`)", "}"],
                ("go", _) => &["_ = '{'"],
                ("java", 1) => &["String s = \"}{{\";"],
                ("java", 3) => &["if (a) {", "    b(\"\"\"", "    }\" {", "    \"\"\");", "}"],
                ("java", _) => &["char c = '\"', d = '}';"],
                ("cs", 1) => &["var s = @\"}{{\\\";"],
                ("cs", 3) => &["if (a) {", "    b(\"\"\"", "    }\" {", "    \"\"\");", "}"],
                ("cs", _) => &["char c = '\"', d = '}';"],
                ("rs", 1) => &["let s = \"}{{\";"],
                ("rs", 3) => &["if a {", "    b::<'static>('{', b'}');", "}"],
                ("rs", _) => &["let r = r#\"}\"{\"#;"],
                (_, 1) => &["const s = \"}{{\";"],
                (_, 3) => &["if (a) {", "    b(`}${c(\"{\") + `}`}{`);", "}"],
                _ => &["const r = '{\"';"],
            };
            for l in lines {
                self.put(indent, l);
            }
        }

        /// A signature, `before(...)after`, over one line or several.
        fn signature(&mut self, d: &Def, indent: usize, before: &str, after: &str) {
            if !d.wide {
                self.put(indent, &format!("{before}(){after}"));
                return;
            }
            self.mark("multi-line signature");
            self.put(indent, &format!("{before}("));
            let (a, b) = match self.ext {
                "ts" => ("a: string,", "b: { c: string },"),
                "go" => ("a int,", "b struct{},"),
                "java" => ("int a,", "String b"),
                "cs" => ("int a,", "string b"),
                "rs" => ("a: u8,", "b: &'static str,"),
                _ => ("a,", "b,"),
            };
            self.put(indent + 1, a);
            self.put(indent + 1, b);
            self.put(indent, &format!("){after}"));
        }

        /// A function or method with its body.
        fn callable(&mut self, d: &Def, indent: usize, before: &str) {
            if self.ext == "py" {
                self.signature(d, indent, before, ":");
                self.body(indent + 1, d.text);
            } else if d.text % 5 == 0 && !d.wide {
                self.put(indent, &format!("{before}() {{}}"));
            } else {
                self.signature(d, indent, before, " {");
                self.body(indent + 1, d.text);
                self.put(indent, "}");
            }
        }

        /// What stands between the last member and the closer.
        fn tail(&mut self, d: &Def, indent: usize, block_ok: bool) {
            match d.tail {
                2 | 3 => {
                    if d.tail == 3 {
                        self.put(0, "");
                    }
                    // Odd: never a Rust doc comment, which needs an item.
                    self.comment(indent, d.text | 1, false);
                    self.mark("comment before closer");
                }
                4 if block_ok => {
                    self.put(indent, "static {");
                    self.body(indent + 1, d.text);
                    self.put(indent, "}");
                    self.mark("static block before closer");
                }
                5 => self.comment(indent, d.text, true),
                _ => {}
            }
        }

        fn ecma(&mut self, d: &Def) {
            let ts = self.ext == "ts";
            match d.shape % if ts { 9 } else { 5 } {
                0 => {
                    let n = self.fresh();
                    let at = self.lead(d, 0, ("fn", &n, true), false, false);
                    self.callable(d, 0, &format!("function {n}"));
                    self.finish(at);
                    self.mark("function");
                }
                1 => {
                    let n = self.fresh();
                    let at = self.lead(d, 0, ("const", &n, true), false, false);
                    self.put(0, &format!("const {n} = \"}}{{{{\";"));
                    self.finish(at);
                    self.mark("constant");
                }
                2 => {
                    let owner = format!("if (x{})", self.serial);
                    self.put(0, &format!("{owner} {{"));
                    self.ecma_class(d, 1, &format!("{owner}/"));
                    self.put(0, "}");
                    self.mark("class in a block");
                }
                3 | 4 => self.ecma_class(d, 0, ""),
                k => self.ts_type(d, k),
            }
        }

        fn ecma_class(&mut self, d: &Def, indent: usize, scope: &str) {
            let n = self.container(d, scope);
            let full = format!("{scope}{n}");
            let at = self.lead(d, indent, ("class", &full, true), true, false);
            if d.wide {
                self.put(indent, &format!("class {n}"));
                self.put(indent + 1, "extends B {");
            } else {
                self.put(indent, &format!("class {n} {{"));
            }
            for m in &d.parts {
                let n = self.fresh();
                let key = format!("{full}.{n}");
                let at = self.lead(m, indent + 1, ("method", &key, false), true, false);
                match m.shape % 4 {
                    0 => self.put(indent + 1, &format!("{n} = \"}}{{{{\";")),
                    1 => {
                        // Not split: one member, whatever it holds.
                        self.put(indent + 1, &format!("{n} = class {{"));
                        for f in &m.parts {
                            self.callable(f, indent + 2, "f");
                        }
                        self.put(indent + 1, "};");
                        self.mark("nested class");
                    }
                    _ => self.callable(m, indent + 1, &n),
                }
                self.finish(at);
                self.gap(m);
            }
            self.tail(d, indent + 1, true);
            self.put(indent, "}");
            self.finish(at);
            self.mark(if d.parts.is_empty() {
                "empty class"
            } else {
                "class"
            });
        }

        fn ts_type(&mut self, d: &Def, k: u8) {
            let n = self.container(d, "");
            let (label, head, close) = match k {
                5 | 6 => ("interface", format!("interface {n} {{"), "}"),
                7 => ("enum", format!("enum {n} {{"), "}"),
                _ => ("type", format!("type {n} = {{"), "};"),
            };
            let at = self.lead(d, 0, (label, &n, true), false, false);
            self.put(0, &head);
            for m in &d.parts {
                let f = self.fresh();
                let key = format!("{n}.{f}");
                let kind = match m.shape % 2 {
                    _ if label == "enum" => "member",
                    0 => "field",
                    _ => "method",
                };
                let at = self.lead(m, 1, (kind, &key, false), false, false);
                match kind {
                    "member" => self.put(1, &format!("{f} = \"}}{{{{\",")),
                    "field" => self.put(1, &format!("{f}: \"}}{{{{\";")),
                    _ => self.signature(m, 1, &f, ": void;"),
                }
                self.finish(at);
                self.gap(m);
            }
            self.tail(d, 1, false);
            self.put(0, close);
            self.finish(at);
            self.mark(label_shape(label));
        }

        fn python(&mut self, d: &Def, indent: usize, owner: &str, first: bool) {
            let top = owner.is_empty();
            let key = |n: &str| match owner {
                "" => n.to_string(),
                _ => format!("{owner}.{n}"),
            };
            match d.shape % 5 {
                0 => {
                    let n = self.fresh();
                    let label = if top { "const" } else { "method" };
                    let at = self.lead(d, indent, (label, &key(&n), top), false, first);
                    self.put(indent, &format!("{n} = \"}}{{{{\""));
                    self.finish(at);
                    self.mark("constant");
                }
                1 | 2 => {
                    let n = self.fresh();
                    let label = if top { "fn" } else { "method" };
                    let at = self.lead(d, indent, (label, &key(&n), top), true, first);
                    self.callable(d, indent, &format!("def {n}"));
                    self.finish(at);
                    self.mark("function");
                }
                _ => {
                    let n = self.container(d, owner);
                    let full = key(&n);
                    let label = if top { "class" } else { "method" };
                    let at = self.lead(d, indent, (label, &full, top), true, first);
                    if d.wide {
                        self.signature(d, indent, &format!("class {n}"), ":");
                    } else {
                        self.put(indent, &format!("class {n}:"));
                    }
                    if d.parts.is_empty() {
                        self.put(indent + 1, "pass");
                    }
                    for (i, m) in d.parts.iter().enumerate() {
                        self.python(m, indent + 1, &full, i == 0);
                        // A blank line after the last member is outside.
                        if i + 1 < d.parts.len() {
                            self.gap(m);
                        }
                    }
                    self.finish(at);
                    self.mark(match full.matches('.').count() {
                        0 => "class",
                        1 => "nested class",
                        _ => "class nested twice",
                    });
                }
            }
        }

        fn go(&mut self, d: &Def, k: usize) {
            let n = self.fresh();
            match d.shape % 7 {
                0 => {
                    let at = self.lead(d, 0, ("fn", &n, true), false, false);
                    self.callable(d, 0, &format!("func {n}"));
                    self.finish(at);
                    self.mark("function");
                }
                4 => {
                    let at = self.lead(d, 0, ("const", &n, true), false, false);
                    self.put(0, &format!("const {n} = \"}}{{{{\""));
                    self.finish(at);
                    self.mark("constant");
                }
                5 | 6 => {
                    let at = usize::from(d.text) % self.types.len().max(1);
                    let own = self.types.get(at).cloned();
                    let recv = own.unwrap_or_else(|| "Elsewhere".to_string());
                    match recv[1..].parse::<usize>() {
                        Ok(t) if t < k => self.mark("receiver after its type"),
                        Ok(_) => self.mark("receiver before its type"),
                        Err(_) => {}
                    }
                    let at =
                        self.lead(d, 0, ("method", &format!("{recv}.{n}"), true), false, false);
                    let star = if d.again { "*" } else { "" };
                    self.callable(d, 0, &format!("func (r {star}{recv}) {n}"));
                    self.finish(at);
                }
                s => {
                    let mut n = format!("T{k}");
                    if s == 3 {
                        let at = self.lead(d, 0, ("type", &n, true), false, false);
                        self.put(0, &format!("type {n} struct{{}}"));
                        self.finish(at);
                        self.mark("one-line type");
                        return;
                    }
                    let last = self.containers.get("").and_then(|c| c.last()).cloned();
                    if let Some(last) = last.filter(|_| d.again) {
                        self.mark("repeated container");
                        n = last;
                    }
                    let names = self.containers.entry(String::new()).or_default();
                    names.push(n.clone());
                    let at = self.lead(d, 0, ("type", &n, true), false, false);
                    let word = if s == 1 { "struct" } else { "interface" };
                    self.put(0, &format!("type {n} {word} {{"));
                    for m in &d.parts {
                        let f = self.fresh();
                        let key = format!("{n}.{f}");
                        let at = self.lead(m, 1, ("type", &key, false), false, false);
                        match s {
                            1 if m.wide => {
                                self.put(1, &format!("{f} struct {{"));
                                self.put(2, "x int `json:\"}\"`");
                                self.put(1, "}");
                            }
                            1 => self.put(1, &format!("{f} string `json:\"{{\"`")),
                            _ => self.signature(m, 1, &f, ""),
                        }
                        self.finish(at);
                        self.gap(m);
                    }
                    self.tail(d, 1, false);
                    self.put(0, "}");
                    self.finish(at);
                    self.mark(if s == 1 { "struct" } else { "interface" });
                }
            }
        }

        fn java(&mut self, d: &Def) {
            match d.shape % 5 {
                0 => {
                    let n = self.container(d, "");
                    let at = self.lead(d, 0, ("class", &n, true), true, false);
                    self.put(0, &format!("enum {n} {{"));
                    for (i, m) in d.parts.iter().enumerate() {
                        let f = self.fresh();
                        let key = format!("{n}.{f}");
                        let at = self.lead(m, 1, ("method", &key, false), true, false);
                        let end = if i + 1 < d.parts.len() { ',' } else { ';' };
                        self.put(1, &format!("{f}(\"}}{{{{\"){end}"));
                        self.finish(at);
                        self.gap(m);
                    }
                    self.tail(d, 1, false);
                    self.put(0, "}");
                    self.finish(at);
                    self.mark("enum");
                }
                1 => {
                    let n = self.container(d, "");
                    let at = self.lead(d, 0, ("class", &n, true), true, false);
                    self.put(0, &format!("interface {n} {{"));
                    for m in &d.parts {
                        let f = self.fresh();
                        let key = format!("{n}.{f}");
                        let at = self.lead(m, 1, ("method", &key, false), true, false);
                        self.signature(m, 1, &format!("void {f}"), ";");
                        self.finish(at);
                        self.gap(m);
                    }
                    self.tail(d, 1, false);
                    self.put(0, "}");
                    self.finish(at);
                    self.mark("interface");
                }
                _ => self.java_class(d, 0, ""),
            }
        }

        fn java_class(&mut self, d: &Def, indent: usize, owner: &str) {
            let top = owner.is_empty();
            let n = self.container(d, owner);
            let full = if top {
                n.clone()
            } else {
                format!("{owner}.{n}")
            };
            let label = if top { "class" } else { "method" };
            let at = self.lead(d, indent, (label, &full, top), true, false);
            // A class nested twice is listed whole.
            let whole = usize::from(indent >= 2);
            self.whole += whole;
            if d.wide {
                self.put(indent, &format!("class {n}"));
                self.put(indent + 1, "extends B {");
            } else {
                self.put(indent, &format!("class {n} {{"));
            }
            for m in &d.parts {
                if m.shape % 3 == 2 {
                    self.java_class(m, indent + 1, &full);
                    self.gap(m);
                    continue;
                }
                let f = self.fresh();
                let key = format!("{full}.{f}");
                let at = self.lead(m, indent + 1, ("method", &key, false), true, false);
                if m.shape % 3 == 0 {
                    self.put(indent + 1, &format!("String {f} = \"}}{{{{\";"));
                } else {
                    self.callable(m, indent + 1, &format!("void {f}"));
                }
                self.finish(at);
                self.gap(m);
            }
            self.tail(d, indent + 1, true);
            self.put(indent, "}");
            self.whole -= whole;
            self.finish(at);
            self.mark(match (indent, d.parts.is_empty()) {
                (0, _) => "class",
                (1, true) => "empty nested class",
                (1, false) => "nested class",
                _ => "class nested twice",
            });
        }

        fn csharp(&mut self, d: &Def) {
            match d.shape % 5 {
                0 => {
                    let n = self.container(d, "");
                    let at = self.lead(d, 0, ("class", &n, true), true, false);
                    self.put(0, &format!("enum {n} {{"));
                    for (i, m) in d.parts.iter().enumerate() {
                        let f = self.fresh();
                        let key = format!("{n}.{f}");
                        let at = self.lead(m, 1, ("method", &key, false), true, false);
                        self.put(1, &format!("{f} = {i},"));
                        self.finish(at);
                        self.gap(m);
                    }
                    self.tail(d, 1, false);
                    self.put(0, "}");
                    self.finish(at);
                    self.mark("enum");
                }
                1 => {
                    let n = self.container(d, "");
                    let at = self.lead(d, 0, ("class", &n, true), true, false);
                    self.put(0, &format!("interface {n} {{"));
                    for m in &d.parts {
                        let f = self.fresh();
                        let key = format!("{n}.{f}");
                        let at = self.lead(m, 1, ("method", &key, false), true, false);
                        self.signature(m, 1, &format!("void {f}"), ";");
                        self.finish(at);
                        self.gap(m);
                    }
                    self.tail(d, 1, false);
                    self.put(0, "}");
                    self.finish(at);
                    self.mark("interface");
                }
                _ => self.csharp_class(d, 0, ""),
            }
        }

        fn csharp_class(&mut self, d: &Def, indent: usize, owner: &str) {
            let top = owner.is_empty();
            let n = self.container(d, owner);
            let full = if top {
                n.clone()
            } else {
                format!("{owner}.{n}")
            };
            let label = if top { "class" } else { "method" };
            let at = self.lead(d, indent, (label, &full, top), true, false);
            // A class nested twice is listed whole.
            let whole = usize::from(indent >= 2);
            self.whole += whole;
            if d.wide {
                self.put(indent, &format!("class {n} : B"));
                self.put(indent, "{");
            } else {
                self.put(indent, &format!("class {n} {{"));
            }
            for m in &d.parts {
                if m.shape % 3 == 2 {
                    self.csharp_class(m, indent + 1, &full);
                    self.gap(m);
                    continue;
                }
                let f = self.fresh();
                let key = format!("{full}.{f}");
                let at = self.lead(m, indent + 1, ("method", &key, false), true, false);
                match m.shape % 6 {
                    0 => self.put(indent + 1, &format!("string {f} = \"}}{{{{\";")),
                    3 => self.put(indent + 1, &format!("public int {f} => '}}';")),
                    _ => self.callable(m, indent + 1, &format!("void {f}")),
                }
                self.finish(at);
                self.gap(m);
            }
            self.tail(d, indent + 1, false);
            self.put(indent, "}");
            self.whole -= whole;
            self.finish(at);
            self.mark(match (indent, d.parts.is_empty()) {
                (0, _) => "class",
                (1, true) => "empty nested class",
                (1, false) => "nested class",
                _ => "class nested twice",
            });
        }

        fn rust(&mut self, d: &Def) {
            let (label, word) = match d.shape % 9 {
                0 => {
                    let n = self.fresh();
                    let at = self.lead(d, 0, ("fn", &n, true), true, false);
                    self.callable(d, 0, &format!("fn {n}"));
                    self.finish(at);
                    self.mark("function");
                    return;
                }
                1 => {
                    let n = self.container(d, "");
                    let at = self.lead(d, 0, ("fn", &n, true), true, false);
                    self.rust_arms(d, 0, &n);
                    self.finish(at);
                    return;
                }
                2 => {
                    let n = self.fresh();
                    let at = self.lead(d, 0, ("const", &n, true), true, false);
                    self.put(0, &format!("const {n}: &str = \"}}{{{{\";"));
                    self.finish(at);
                    self.mark("constant");
                    return;
                }
                3 => ("type", "struct"),
                4 => ("type", "enum"),
                5 => ("class", "trait"),
                6 => ("class", "mod"),
                _ => ("class", "impl"),
            };
            let n = self.container(d, "");
            let at = self.lead(d, 0, (label, &n, true), true, false);
            if d.wide && word != "mod" {
                self.put(0, &format!("{word} {n}"));
                self.put(0, "where");
                self.put(1, "[u8; { 1 }]: Sized,");
                self.put(0, "{");
            } else {
                self.put(0, &format!("{word} {n} {{"));
            }
            for m in &d.parts {
                let f = self.fresh();
                let (f, key) = match (word, m.shape % 3) {
                    ("struct", _) => (f.clone(), format!("{n}.field {f}")),
                    ("mod", 0) => (f.clone(), format!("{n}.mod {f}")),
                    _ => (f.clone(), format!("{n}.{f}")),
                };
                let at = self.lead(m, 1, ("method", &key, false), true, false);
                match (word, m.shape % 3) {
                    ("struct", _) => self.put(1, &format!("{f}: [u8; {{ 1 }}],")),
                    ("enum", _) if m.wide => {
                        self.put(1, &format!("{f} {{"));
                        self.put(2, "a: u8,");
                        self.put(1, "},");
                    }
                    ("enum", _) => self.put(1, &format!("{f}(u8),")),
                    ("mod", 0) => {
                        self.put(1, &format!("mod {f} {{"));
                        self.callable(m, 2, "fn f");
                        self.put(1, "}");
                    }
                    ("trait", 0) => self.signature(m, 1, &format!("fn {f}"), ";"),
                    ("impl", 0) => self.rust_arms(m, 1, &key),
                    ("impl", 1) => self.put(1, &format!("const {f}: char = '}}';")),
                    _ => self.callable(m, 1, &format!("fn {f}")),
                }
                self.finish(at);
                self.gap(m);
            }
            self.tail(d, 1, false);
            self.put(0, "}");
            self.finish(at);
            self.mark(match word {
                "struct" => "struct",
                "enum" => "enum",
                "trait" => "trait",
                "mod" => "mod",
                _ => "impl",
            });
        }

        /// A function `key` that dispatches on a `match`, split into its arms.
        fn rust_arms(&mut self, d: &Def, indent: usize, key: &str) {
            let n = key.rsplit('.').next().unwrap_or(key);
            self.signature(d, indent, &format!("fn {n}"), " {");
            self.put(indent + 1, "match c {");
            for m in &d.parts {
                let v = self.fresh();
                let arm = format!("{key}.E::{v}");
                let at = self.lead(m, indent + 2, ("method", &arm, false), true, false);
                if m.wide {
                    self.put(indent + 2, &format!("E::{v} {{ .. }} => {{"));
                    self.body(indent + 3, m.text);
                    self.put(indent + 2, "}");
                } else {
                    self.put(indent + 2, &format!("E::{v} => \"}}{{{{\","));
                }
                self.finish(at);
                self.gap(m);
            }
            self.tail(d, indent + 2, false);
            self.put(indent + 1, "}");
            self.body(indent + 1, d.text);
            self.put(indent, "}");
            if !d.parts.is_empty() {
                self.mark(if indent == 0 {
                    "function with arms"
                } else {
                    "method with arms"
                });
            }
        }
    }

    fn label_shape(label: &str) -> &'static str {
        match label {
            "interface" => "interface",
            "enum" => "enum",
            _ => "object type",
        }
    }

    fn outline_of(ext: &str, src: &str) -> Outline {
        outline(Language::from_path(Path::new(&format!("a.{ext}"))), src)
    }

    fn entities(ext: &str, src: &str) -> Result<Vec<Item>, TestCaseError> {
        match outline_of(ext, src) {
            Outline::Entities { items, .. } => Ok(items),
            other => Err(TestCaseError::fail(format!("{ext}: {other:?}\n{src}"))),
        }
    }

    /// `name` without the number of a repeated key; no generated name has
    /// a `#` of its own.
    fn plain(name: &str) -> &str {
        name.split('#').next().unwrap_or(name)
    }

    /// `items` as the lines they print, in order.
    fn listed(items: &[Item]) -> Vec<Want> {
        let want = |i: &Item, top| Want {
            label: i.label.to_string(),
            name: plain(&i.name).to_string(),
            start: i.start,
            end: i.end,
            top,
        };
        let mut out = Vec::new();
        for i in items {
            out.push(want(i, true));
            out.extend(i.members.iter().map(|m| want(m, false)));
        }
        out
    }

    /// Members lie in their container, a dotted member in the one it is
    /// nested in, and other siblings follow each other. With `strict`, they
    /// share no line; else at most the one where they meet.
    fn check_ranges(items: &[Item], strict: bool) -> Result<(), String> {
        fn siblings(items: &[Item], strict: bool) -> Result<(), String> {
            // The items the current one may be nested in, outermost first.
            let mut stack: Vec<&Item> = Vec::new();
            for i in items {
                if i.start > i.end {
                    return Err(format!("backwards: {i:?}"));
                }
                while let Some(o) = stack.last() {
                    let nested = i.short.starts_with(&format!("{}.", plain(&o.short)));
                    if nested {
                        if i.start < o.start || i.end > o.end {
                            return Err(format!("{} leaves {}", i.name, o.name));
                        }
                        break;
                    }
                    if i.start < o.end + usize::from(strict) {
                        return Err(format!("{} overlaps {}", i.name, o.name));
                    }
                    stack.pop();
                }
                stack.push(i);
            }
            Ok(())
        }
        // Top-level items never nest (a Go method `T.M` stands beside `T`).
        for w in items.windows(2) {
            if w[1].start < w[0].end + usize::from(strict) {
                return Err(format!("{} overlaps {}", w[1].name, w[0].name));
            }
        }
        for i in items {
            siblings(&i.members, strict)?;
            for m in &i.members {
                if m.start < i.start || m.end > i.end || !m.members.is_empty() {
                    return Err(format!("{} leaves {}", m.name, i.name));
                }
            }
        }
        Ok(())
    }

    /// The file cut before the brace that closes its last definition, if it
    /// ends in one.
    fn without_last_brace(src: &str) -> Option<&str> {
        let body = src.trim_end().trim_end_matches(';');
        body.strip_suffix('}')
    }

    /// Damage to a file; any result may or may not still parse.
    #[derive(Debug, Clone)]
    enum Damage {
        Cut(Index),
        Drop(Index, usize),
        Move(Index, usize, Index),
        Insert(Index, String),
        Crlf,
        NoNewline,
        Replace(String),
    }

    fn damage() -> impl Strategy<Value = Damage> {
        let bits = "[{}()\"'`/*#\\\\\n\r\t :;,.$@=a-c0é\u{1f980}\u{2028}]{1,6}";
        prop_oneof![
            4 => any::<Index>().prop_map(Damage::Cut),
            3 => (any::<Index>(), 1usize..4).prop_map(|(a, n)| Damage::Drop(a, n)),
            3 => (any::<Index>(), 1usize..6, any::<Index>())
                .prop_map(|(a, n, b)| Damage::Move(a, n, b)),
            3 => (any::<Index>(), bits).prop_map(|(a, s)| Damage::Insert(a, s)),
            2 => Just(Damage::Crlf),
            2 => Just(Damage::NoNewline),
            1 => "\\PC{0,40}".prop_map(Damage::Replace),
        ]
    }

    fn apply(src: &str, damage: &Damage) -> String {
        let boundary = |at: &Index| {
            let mut i = at.index(src.len() + 1);
            while !src.is_char_boundary(i) {
                i -= 1;
            }
            i
        };
        let mut lines: Vec<&str> = src.split_inclusive('\n').collect();
        let mut take = |a: &Index, n: usize| -> Vec<&str> {
            let a = a.index(lines.len() + 1);
            let b = (a + n).min(lines.len());
            lines.drain(a..b).collect()
        };
        match damage {
            Damage::Cut(a) => src[..boundary(a)].to_string(),
            Damage::Drop(a, n) => {
                take(a, *n);
                lines.concat()
            }
            Damage::Move(a, n, b) => {
                let moved = take(a, *n);
                let b = b.index(lines.len() + 1);
                lines.splice(b..b, moved);
                lines.concat()
            }
            Damage::Insert(a, s) => {
                let (head, tail) = src.split_at(boundary(a));
                format!("{head}{s}{tail}")
            }
            Damage::Crlf => src.replace('\n', "\r\n"),
            Damage::NoNewline => src.trim_end().to_string(),
            Damage::Replace(s) => s.clone(),
        }
    }

    proptest! {
        #![proptest_config(config())]

        /// Every definition is listed once, in order, with its kind, name
        /// and lines, under its own class or type; so is what gets printed.
        #[test]
        fn lists_each_definition_once_under_its_owner(defs in defs(), crlf in any::<bool>()) {
            for ext in EXTS {
                let p = page(ext, &defs);
                let src = if crlf { p.text.replace('\n', "\r\n") } else { p.text };
                let items = entities(ext, &src)?;
                prop_assert_eq!(listed(&items), p.want.clone(), "{}\n{}", ext, src);
                // Each member's owner is the container listed before it.
                for i in &items {
                    for m in &i.members {
                        prop_assert_eq!(format!("{}.{}", plain(&i.name), m.short), m.name.clone());
                    }
                }

                let path = format!("a.{ext}");
                let mut printed = String::new();
                outline_of(ext, &src).render(&path, false, &mut printed);
                let mut owner = String::new();
                let want: Vec<String> = p.want.iter().map(|w| {
                    let (pad, name) = if w.top {
                        owner = format!("{}.", w.name);
                        ("", w.name.as_str())
                    } else {
                        ("  ", w.name.strip_prefix(owner.as_str()).unwrap_or("?"))
                    };
                    format!("{pad}{} {name} {}-{}", w.label, w.start, w.end)
                }).collect();
                let printed: Vec<String> = printed.lines().map(|l| {
                    let (head, range) = l.rsplit_once(' ').unwrap_or((l, ""));
                    format!("{} {range}", plain(head))
                }).collect();
                prop_assert_eq!(printed, want, "{}\n{}", ext, src);
            }
        }

        #[test]
        fn ranges_nest_and_siblings_do_not_overlap(defs in defs()) {
            for ext in EXTS {
                let src = page(ext, &defs).text;
                if let Err(e) = check_ranges(&entities(ext, &src)?, true) {
                    prop_assert!(false, "{}: {}\n{}", ext, e, src);
                }
            }
        }

        /// A file that doesn't parse, or in no known language, says so and
        /// lists nothing.
        #[test]
        fn broken_or_unsupported_says_so(defs in defs()) {
            for ext in EXTS {
                let src = page(ext, &defs).text;
                let mut broken = vec![if ext == "py" {
                    format!("{src}def (:\n")
                } else {
                    format!("{src}\n}}\n")
                }];
                if ext != "py" {
                    broken.extend(without_last_brace(&src).map(str::to_string));
                }
                let mut cases: Vec<(&str, String)> = broken.into_iter().map(|b| (ext, b)).collect();
                cases.push(("txt", src));
                for (ext, src) in cases {
                    let o = outline_of(ext, &src);
                    let told = match &o {
                        Outline::Unsupported { .. } => ext == "txt",
                        Outline::Unparsed { .. } => ext != "txt",
                        Outline::Entities { .. } => false,
                    };
                    prop_assert!(told, "{}: {:?}\n{}", ext, o, src);
                    let mut text = String::new();
                    o.render("f", false, &mut text);
                    prop_assert!(text.ends_with(" lines (no outline)\n"), "{}", text);
                    prop_assert_eq!(text.lines().count(), 1);
                    let json = o.to_json("f");
                    prop_assert!(json["error"].is_string(), "{}", json);
                    prop_assert_eq!(&json["entities"], &json!([]));
                }
            }
        }

        /// Damaged files never panic, and whatever still parses has ranges
        /// that fit the file.
        #[test]
        fn garbage_never_panics(
            defs in defs(),
            damage in prop::collection::vec(damage(), 1..4),
        ) {
            for ext in EXTS {
                let src = damage.iter().fold(page(ext, &defs).text, |s, d| apply(&s, d));
                let o = outline_of(ext, &src);
                o.render("f", true, &mut String::new());
                o.to_json("f");
                let Outline::Entities { items, lines, .. } = o else { continue };
                if let Err(e) = check_ranges(&items, false) {
                    prop_assert!(false, "{}: {}\n{}", ext, e, src);
                }
                for i in items.iter().flat_map(|i| std::iter::once(i).chain(&i.members)) {
                    prop_assert!(i.start >= 1 && i.end <= lines, "{}: {:?}\n{}", ext, i, src);
                    prop_assert!(src.get(i.bytes.clone()).is_some(), "{}: {:?}\n{}", ext, i, src);
                }
            }
        }
    }

    /// The properties above can't pass vacuously: the generator writes every
    /// shape in every language that has it, and the damage leaves both files
    /// that parse and files that don't.
    #[test]
    fn generator_reaches_every_shape() {
        let mut seen: BTreeMap<(&str, &str), u32> = BTreeMap::new();
        let counts = std::cell::RefCell::new(&mut seen);
        TestRunner::new(config())
            .run(&(defs(), damage()), |(defs, damage)| {
                let mut seen = counts.borrow_mut();
                for ext in EXTS {
                    let p = page(ext, &defs);
                    for (shape, n) in &p.seen {
                        *seen.entry((ext, *shape)).or_default() += n;
                    }
                    let members = p.want.iter().filter(|w| !w.top).count();
                    let members = u32::try_from(members).unwrap_or(u32::MAX);
                    *seen.entry((ext, "member")).or_default() += members;
                    if without_last_brace(&p.text).is_some() {
                        *seen.entry((ext, "cut before the last brace")).or_default() += 1;
                    }
                    let what = match outline_of(ext, &apply(&p.text, &damage)) {
                        Outline::Entities { items, .. } if items.is_empty() => continue,
                        Outline::Entities { .. } => "damaged but parses",
                        _ => "damaged and broken",
                    };
                    *seen.entry((ext, what)).or_default() += 1;
                }
                Ok(())
            })
            .unwrap();
        let all = [
            "function",
            "member",
            "constant",
            "repeated container",
            "attached comment",
            "detached comment",
            "bracket in comment",
            "brace in string",
            "multi-line signature",
            "damaged but parses",
            "damaged and broken",
        ];
        let own: [(&str, &[&str]); 7] = [
            (
                "ts",
                &[
                    "class",
                    "empty class",
                    "nested class",
                    "class in a block",
                    "interface",
                    "enum",
                    "object type",
                    "decorator",
                    "comment before closer",
                    "static block before closer",
                    "cut before the last brace",
                ],
            ),
            (
                "js",
                &[
                    "class",
                    "empty class",
                    "nested class",
                    "class in a block",
                    "decorator",
                    "comment before closer",
                    "static block before closer",
                    "cut before the last brace",
                ],
            ),
            (
                "py",
                &["class", "nested class", "class nested twice", "decorator"],
            ),
            (
                "go",
                &[
                    "struct",
                    "interface",
                    "one-line type",
                    "receiver before its type",
                    "receiver after its type",
                    "comment before closer",
                    "cut before the last brace",
                ],
            ),
            (
                "java",
                &[
                    "class",
                    "interface",
                    "enum",
                    "nested class",
                    "empty nested class",
                    "class nested twice",
                    "decorator",
                    "comment before closer",
                    "static block before closer",
                    "cut before the last brace",
                ],
            ),
            (
                "cs",
                &[
                    "class",
                    "interface",
                    "enum",
                    "nested class",
                    "empty nested class",
                    "class nested twice",
                    "decorator",
                    "comment before closer",
                    "cut before the last brace",
                ],
            ),
            (
                "rs",
                &[
                    "struct",
                    "enum",
                    "trait",
                    "mod",
                    "impl",
                    "function with arms",
                    "method with arms",
                    "decorator",
                    "comment before closer",
                    "cut before the last brace",
                ],
            ),
        ];
        for (ext, own) in own {
            for shape in all.iter().chain(own) {
                // Java has no top-level functions or constants.
                if matches!(ext, "java" | "cs") && matches!(*shape, "function" | "constant") {
                    continue;
                }
                let n = seen.get(&(ext, *shape)).copied().unwrap_or(0);
                assert!(n >= 20, "{ext}: {shape}: {n}\n{seen:?}");
            }
        }
    }
}
