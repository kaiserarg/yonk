//! Cross-file conflict links (bead yonk-slg.60).
//!
//! git runs the merge driver once per file, so a file can merge cleanly
//! while code it adds calls an entity that conflicts in another file of the
//! same merge. prometheus f6beddd492fd: ours adds a test that calls
//! `setFeatureListOptions` and reads a field that case of it sets; theirs
//! turns that case into a no-op, so `main.go` conflicts inside
//! `setFeatureListOptions`. git conflicts the test file (both sides append a
//! test at the same spot), the entity merge combines both tests cleanly, and
//! the human dropped ours' test when resolving `main.go`: a clean test file
//! that no longer matches the code it tests.
//!
//! The rule: during one merge the driver records the entities each file
//! leaves in conflict ([`RunLog`]). A file whose entity merge is clean, where
//! a side's added lines use the name of an entity that is in conflict in
//! another file of the merge ([`RunLog::conflict_used_by`]), keeps git's conflict when
//! git's line merge conflicts it, and is reported (a finding on stderr)
//! when git's line merge is clean too: never worse than git, never a false
//! clean merge Yonk alone made. git merges files in reverse path order, so a
//! file merged *before* the conflicting one cannot be changed afterwards;
//! for those the log keeps the file's added names ([`RunLog::clean`]) and the
//! later conflict reports the link instead.
//!
//! Only code files take part ([`is_code_path`]): a changelog or doc such as
//! express's `History.md` names entities in prose (`mime`, `express`), which
//! would link it to unrelated conflicts and keep git's conflict for nothing
//! (bead yonk-d6fw).
//!
//! Everything here is pure text handling; the driver (`yonk merge`) owns the
//! file under `.git/yonk/` and the merge key.

use std::collections::BTreeSet;

/// The record one merge keeps in `.git/yonk/merge-run`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunLog {
    /// Identifies the merge (HEAD plus the merged commits): a log with
    /// another key belongs to an earlier merge and is ignored.
    pub key: String,
    /// `(path, entity name)` of each entity left in conflict.
    pub conflicts: Vec<(String, String)>,
    /// `(path, names its sides added)` of each file Yonk merged cleanly
    /// where git's line merge conflicts: the merges a later conflict could
    /// make false.
    pub clean: Vec<(String, Vec<String>)>,
    /// Each file found linked to a conflict in another file, so
    /// `yonk conflicts` can list it next to that conflict (bead yonk-0hko).
    pub links: Vec<Link>,
}

/// A file whose new code uses an entity another file of the merge left in
/// conflict: review it when resolving that conflict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    /// The linked file, whose sides' new code uses `entity`.
    pub path: String,
    /// The file where `entity` conflicts.
    pub conflict: String,
    /// The conflicted entity's name.
    pub entity: String,
    /// Whether `path` kept git's conflict for it; otherwise it merged
    /// cleanly (with Yonk's entity merge, or as git's line merge does).
    pub kept_conflict: bool,
}

impl RunLog {
    /// Parse a log; `None` when it is not one (then it is replaced).
    /// Lines: `key\t<key>`, `conflict\t<path>\t<name>`,
    /// `clean\t<path>\t<name> <name> ...`,
    /// `link\t<path>\t<conflict path>\t<entity>\t<clean|kept>`, with the
    /// fields escaped as [`RunLog::render`] does.
    pub fn parse(text: &str) -> Option<RunLog> {
        let mut lines = text.lines();
        let key = lines.next()?.strip_prefix("key\t").map(unescape)?;
        let mut log = RunLog {
            key,
            ..RunLog::default()
        };
        for line in lines {
            let mut parts = line.splitn(3, '\t');
            let (Some(tag), Some(path), Some(rest)) = (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            match tag {
                "conflict" => log.conflicts.push((unescape(path), unescape(rest))),
                "clean" => log.clean.push((
                    unescape(path),
                    rest.split_whitespace().map(str::to_owned).collect(),
                )),
                "link" => {
                    let mut f = rest.splitn(3, '\t');
                    if let (Some(conflict), Some(entity), Some(how)) =
                        (f.next(), f.next(), f.next())
                    {
                        log.links.push(Link {
                            path: unescape(path),
                            conflict: unescape(conflict),
                            entity: unescape(entity),
                            kept_conflict: how == "kept",
                        });
                    }
                }
                _ => {}
            }
        }
        Some(log)
    }

    /// The log as [`RunLog::parse`] reads it. Tabs, newlines and backslashes
    /// in the key, paths or entity names (git paths can hold them) are written
    /// as `\t`, `\n`, `\r` and `\\`, so a path reads back as itself and is
    /// never taken for another file.
    pub fn render(&self) -> String {
        let mut out = format!("key\t{}\n", escape(&self.key));
        for (path, name) in &self.conflicts {
            out.push_str(&format!("conflict\t{}\t{}\n", escape(path), escape(name)));
        }
        for (path, names) in &self.clean {
            out.push_str(&format!("clean\t{}\t{}\n", escape(path), names.join(" ")));
        }
        for l in &self.links {
            let how = if l.kept_conflict { "kept" } else { "clean" };
            out.push_str(&format!(
                "link\t{}\t{}\t{}\t{how}\n",
                escape(&l.path),
                escape(&l.conflict),
                escape(&l.entity)
            ));
        }
        out
    }

    /// Record `link` unless the log already links the same file to the
    /// same entity of the same conflict; `true` when it was added.
    pub fn add_link(&mut self, link: Link) -> bool {
        let known = self
            .links
            .iter()
            .any(|l| l.path == link.path && l.conflict == link.conflict && l.entity == link.entity);
        if !known {
            self.links.push(link);
        }
        !known
    }

    /// The files linked to a conflict in `conflict` (its path), in the
    /// order they were found.
    pub fn links_to(&self, conflict: &str) -> Vec<&Link> {
        self.links
            .iter()
            .filter(|l| l.conflict == conflict)
            .collect()
    }

    /// The first entity in conflict in a file other than `path` whose name
    /// `used` holds: `(other path, entity name)`.
    pub fn conflict_used_by(&self, path: &str, used: &BTreeSet<String>) -> Option<(&str, &str)> {
        self.conflicts.iter().find_map(|(p, name)| {
            (p != path && short_name(name).is_some_and(|s| used.contains(s)))
                .then_some((p.as_str(), name.as_str()))
        })
    }

    /// Earlier clean files (other than `path`) whose added names include the
    /// short name of one of `names`: `(clean path, entity name)`.
    pub fn clean_users_of<'a>(
        &'a self,
        path: &str,
        names: &'a [String],
    ) -> Vec<(&'a str, &'a str)> {
        let mut out = Vec::new();
        for (p, added) in &self.clean {
            if p == path {
                continue;
            }
            for name in names {
                if short_name(name).is_some_and(|s| added.iter().any(|a| a == s)) {
                    out.push((p.as_str(), name.as_str()));
                }
            }
        }
        out
    }
}

/// `s` as one field of the log: no tab or line break (see [`RunLog::render`]).
fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out
}

/// The text [`escape`] wrote. An escape it never writes (a torn or foreign
/// log) is kept as it is.
fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('\\') => out.push('\\'),
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            other => {
                out.push('\\');
                out.extend(other);
            }
        }
    }
    out
}

/// Whether the file at `path` is code the cross-file rule links: a file of
/// a language Yonk parses at the entity level ([`crate::Language`]).
/// Changelogs, docs, config and lock files are not, so their prose or keys
/// never link them to a conflicting entity, and their sections never count
/// as conflicted entities another file could use.
pub fn is_code_path(path: &str) -> bool {
    crate::Language::from_path(std::path::Path::new(path)).is_some()
}

/// The name a use of entity `name` spells: its last segment
/// (`flagConfig.setFeatureListOptions` -> `setFeatureListOptions`), without
/// a duplicate's `#n` suffix. `None` for names no code spells (empty, or
/// shorter than three characters, which would match too much).
pub fn short_name(name: &str) -> Option<&str> {
    let name = name.split('#').next().unwrap_or(name);
    let last = name.rsplit(['.', ':', '/']).next().unwrap_or(name).trim();
    (last.chars().count() >= 3 && last.chars().all(is_ident_char)).then_some(last)
}

/// Identifiers in the lines `side` has and `base` lacks (compared trimmed),
/// outside string literals and `//` comments. A rough "added code" that
/// needs no parse: enough to see that a side's new code names an entity.
pub fn added_identifiers(base: &str, side: &str) -> BTreeSet<String> {
    let old: std::collections::HashSet<&str> = base.lines().map(str::trim).collect();
    let mut out = BTreeSet::new();
    for line in side.lines().map(str::trim) {
        if line.is_empty() || old.contains(line) {
            continue;
        }
        identifiers(line, &mut out);
    }
    out
}

/// The names both sides added ([`added_identifiers`] of each, joined).
pub fn added_by_either(base: &str, ours: &str, theirs: &str) -> BTreeSet<String> {
    let mut used = added_identifiers(base, ours);
    used.extend(added_identifiers(base, theirs));
    used
}

fn is_ident_char(c: char) -> bool {
    c == '_' || c == '$' || c.is_alphanumeric()
}

/// Push the identifiers of one line, skipping quoted strings and a `//`
/// comment. Identifiers start with a letter, `_` or `$`. A quote the line
/// never closes (an apostrophe in JSX text, the end of a multi-line string) is
/// punctuation: skipping the rest of the line would miss the names after it.
fn identifiers(line: &str, out: &mut BTreeSet<String>) {
    let mut chars = line.char_indices().peekable();
    // Quotes found to be unclosed, so a long line is not scanned again for each.
    let mut unclosed = String::new();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' | '\'' | '`' if !unclosed.contains(c) => {
                // Skip to the closing quote, honouring backslash escapes.
                let mut rest = chars.clone();
                let mut escaped = false;
                let mut closed = false;
                for (_, d) in rest.by_ref() {
                    if escaped {
                        escaped = false;
                    } else if d == '\\' {
                        escaped = true;
                    } else if d == c {
                        closed = true;
                        break;
                    }
                }
                if closed {
                    chars = rest;
                } else {
                    unclosed.push(c);
                }
            }
            '/' if line[i + 1..].starts_with('/') => return,
            c if c == '_' || c == '$' || c.is_alphabetic() => {
                let mut end = i + c.len_utf8();
                while let Some(&(j, d)) = chars.peek() {
                    if !is_ident_char(d) {
                        break;
                    }
                    end = j + d.len_utf8();
                    chars.next();
                }
                out.insert(line[i..end].to_owned());
            }
            c if c.is_ascii_digit() => {
                // A number literal (`0x1f`, `1e9`): not an identifier.
                while chars.peek().is_some_and(|&(_, d)| is_ident_char(d)) {
                    chars.next();
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn only_code_files_are_linked() {
        for (path, want) in [
            ("cmd/prometheus/features_test.go", true),
            ("lib/application.js", true),
            ("src/app.tsx", true),
            ("pkg/mod.py", true),
            ("History.md", false),
            ("CHANGELOG.md", false),
            ("docs/guide.rst", false),
            ("README", false),
            ("package.json", false),
            ("go.sum", false),
            ("config.yaml", false),
            ("", false),
        ] {
            assert_eq!(is_code_path(path), want, "{path:?}");
        }
    }

    #[test]
    fn short_names() {
        for (name, want) in [
            ("setFeatureListOptions", Some("setFeatureListOptions")),
            (
                "flagConfig.setFeatureListOptions",
                Some("setFeatureListOptions"),
            ),
            ("Server::handle", Some("handle")),
            ("helper#2", Some("helper")),
            ("go", None),
            ("", None),
            ("import os", None),
        ] {
            assert_eq!(short_name(name), want, "{name:?}");
        }
    }

    #[test]
    fn added_identifiers_skip_strings_comments_numbers_and_kept_lines() {
        let base = "func a() {\n\tb()\n}\n";
        let side = "func a() {\n\tb()\n\tc.callMe(\"notAName\", 0x1f) // commentName\n}\n";
        assert_eq!(added_identifiers(base, side), set(&["c", "callMe"]));
        // Indentation alone is not added code.
        assert!(added_identifiers(base, "func a() {\n  b()\n}\n").is_empty());
        // An escaped quote does not end a string.
        assert_eq!(
            added_identifiers("", r#"x := "a\"inString" + 'q' + yName"#),
            set(&["x", "yName"])
        );
    }

    #[test]
    fn added_identifiers_read_past_an_unclosed_quote() {
        for (line, want) in [
            // An apostrophe in JSX text.
            (
                "<p>Don't {callMe()}</p>",
                &["p", "Don", "t", "callMe"] as &[_],
            ),
            // The last line of a multi-line string.
            ("end` + callMe()", &["end", "callMe"]),
            // Later strings and comments still hide their names.
            (
                "Don't {callMe(\"inString\")} // inComment",
                &["Don", "t", "callMe"],
            ),
            // Every quote left is escaped, so none closes the first.
            (r"a' \' callMe \'", &["a", "callMe"]),
        ] {
            assert_eq!(added_identifiers("", line), set(want), "{line:?}");
        }
    }

    #[test]
    fn a_path_with_a_tab_is_never_taken_for_another_file() {
        let log = RunLog {
            key: "k\t\r\n".into(),
            conflicts: vec![("a\tb.go".into(), "setA".into())],
            ..RunLog::default()
        };
        let back = RunLog::parse(&log.render()).expect("parses");
        assert_eq!(back, log);
        let used = set(&["setA"]);
        // The file's own conflict does not link it; it links the others.
        assert_eq!(back.conflict_used_by("a\tb.go", &used), None);
        for other in ["a b.go", "a\\tb.go"] {
            assert_eq!(
                back.conflict_used_by(other, &used),
                Some(("a\tb.go", "setA")),
                "{other:?}"
            );
        }
        // An escape no log writes is kept.
        let foreign = RunLog::parse("key\ta\\qb\\").expect("parses");
        assert_eq!(foreign.key, "a\\qb\\");
        assert_eq!(RunLog::parse(&foreign.render()), Some(foreign));
    }

    #[test]
    fn run_log_round_trips_and_ignores_junk() {
        let log = RunLog {
            key: "abc GITHEAD_x".into(),
            conflicts: vec![(
                "cmd/main.go".into(),
                "flagConfig.setFeatureListOptions".into(),
            )],
            clean: vec![("cmd/a_test.go".into(), vec!["t".into(), "setX".into()])],
            links: vec![Link {
                path: "cmd/a_test.go".into(),
                conflict: "cmd/main.go".into(),
                entity: "flagConfig.setFeatureListOptions".into(),
                kept_conflict: true,
            }],
        };
        assert_eq!(RunLog::parse(&log.render()), Some(log.clone()));
        assert_eq!(RunLog::parse("garbage\n"), None);
        assert_eq!(RunLog::parse(""), None);
        let junk = format!("{}bogus\nconflict\tonly-two\n", log.render());
        assert_eq!(RunLog::parse(&junk), Some(log));
    }

    #[test]
    fn conflict_used_by_needs_another_file_and_a_used_name() {
        let log = RunLog {
            key: "k".into(),
            conflicts: vec![
                ("main.go".into(), "flagConfig.setFeatureListOptions".into()),
                ("self.go".into(), "selfOnly".into()),
            ],
            clean: vec![],
            links: vec![],
        };
        let used = set(&["c", "setFeatureListOptions", "selfOnly"]);
        assert_eq!(
            log.conflict_used_by("features_test.go", &used),
            Some(("main.go", "flagConfig.setFeatureListOptions"))
        );
        // A conflict in the same file is not a cross-file link.
        assert_eq!(
            log.conflict_used_by("main.go", &set(&["setFeatureListOptions"])),
            None
        );
        // New code that uses only non-conflicted names is not linked.
        assert_eq!(
            log.conflict_used_by("a.go", &set(&["otherFunc", "c"])),
            None
        );
    }

    #[test]
    fn clean_users_of_finds_earlier_clean_files() {
        let log = RunLog {
            key: "k".into(),
            conflicts: vec![],
            clean: vec![
                ("foo_test.go".into(), vec!["t".into(), "parseFoo".into()]),
                ("bar_test.go".into(), vec!["parseBar".into()]),
            ],
            links: vec![],
        };
        let names = vec!["parseFoo".to_string()];
        assert_eq!(
            log.clean_users_of("foo.go", &names),
            vec![("foo_test.go", "parseFoo")]
        );
        assert!(log.clean_users_of("foo_test.go", &names).is_empty());
    }

    #[test]
    fn links_round_trip_dedupe_and_list_per_conflict() {
        let link = |path: &str, conflict: &str, entity: &str, kept_conflict| Link {
            path: path.into(),
            conflict: conflict.into(),
            entity: entity.into(),
            kept_conflict,
        };
        let mut log = RunLog {
            key: "k".into(),
            ..RunLog::default()
        };
        assert!(log.add_link(link("a_test.go", "main.go", "f.setX", false)));
        // The same file, conflict and entity is recorded once.
        assert!(!log.add_link(link("a_test.go", "main.go", "f.setX", true)));
        assert!(log.add_link(link("b_test.go", "main.go", "f.setX", true)));
        assert!(log.add_link(link("a_test.go", "util.go", "helper", false)));
        let parsed = RunLog::parse(&log.render()).expect("parses");
        assert_eq!(parsed, log);
        let to_main: Vec<_> = parsed
            .links_to("main.go")
            .iter()
            .map(|l| l.path.as_str())
            .collect();
        assert_eq!(to_main, ["a_test.go", "b_test.go"]);
        assert!(!parsed.links_to("main.go")[0].kept_conflict);
        assert!(parsed.links_to("b_test.go").is_empty());
        // A tab in a path neither shifts the fields nor changes the path; a
        // short link line is junk.
        let mut tabbed = RunLog::default();
        tabbed.add_link(link("a\tb.go", "main.go", "f", false));
        let back = RunLog::parse(&tabbed.render()).expect("parses");
        assert_eq!(back.links[0].path, "a\tb.go");
        assert_eq!(back.links[0].conflict, "main.go");
        let junk = format!("{}link\tx.go\tmain.go\n", log.render());
        assert_eq!(RunLog::parse(&junk), Some(log));
    }
}

/// Two tests whose added lines use the same conflicted entity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RivalTests {
    pub block: String,
    pub ours: String,
    pub theirs: String,
    pub conflict: String,
    pub entity: String,
}

impl RivalTests {
    /// Describe the pair for review alongside the implementation conflict.
    pub fn message(&self, path: &str) -> String {
        format!("{path}: ours adds test `{}` and theirs adds test `{}` in `{}`; both use `{}`, which conflicts in {}: review them together",
            self.ours, self.theirs, self.block, self.entity, self.conflict)
    }
}

impl RunLog {
    /// Find the first rival pair in source order, independent of how the test file merged.
    pub fn rival_tests(
        &self,
        path: &str,
        base: &str,
        ours: &str,
        theirs: &str,
    ) -> Option<RivalTests> {
        use crate::Language;
        if self.conflicts.is_empty()
            || ours == theirs
            || !matches!(
                Language::from_path(std::path::Path::new(path)),
                Some(Language::JavaScript | Language::TypeScript | Language::Tsx)
            )
        {
            return None;
        }
        let old = base.lines().map(str::trim).collect();
        let theirs = side_tests(&old, theirs);
        for a in side_tests(&old, ours) {
            for b in &theirs {
                if a.block != b.block || (a.title == b.title && a.lines == b.lines) {
                    continue;
                }
                let used = a.ids.intersection(&b.ids).cloned().collect();
                if let Some((file, entity)) = self.conflict_used_by(path, &used) {
                    return Some(RivalTests {
                        block: a.block.into(),
                        ours: a.title.into(),
                        theirs: b.title.into(),
                        conflict: file.into(),
                        entity: entity.into(),
                    });
                }
            }
        }
        None
    }
}

struct SideTest<'a> {
    block: &'a str,
    title: &'a str,
    // Literal-only edits can have identical identifiers.
    lines: Vec<&'a str>,
    ids: BTreeSet<String>,
}

fn side_tests<'a>(old: &std::collections::HashSet<&str>, side: &'a str) -> Vec<SideTest<'a>> {
    let mut tests = Vec::new();
    let mut block = None;
    let mut current: Option<&mut SideTest> = None;
    let mut test_indent = 0;
    for raw in side.lines() {
        let line = raw.trim();
        if let Some(call) = ["describe(", "context(", "suite("]
            .into_iter()
            .find_map(|p| line.strip_prefix(p))
        {
            block = call_title(call);
            current = None;
            continue;
        }
        let indent = raw.len() - raw.trim_start().len();
        let declaration = line
            .strip_prefix("it(")
            .or_else(|| line.strip_prefix("test("));
        if let Some(call) = declaration {
            current = None;
            if let Some((block, title)) = block.zip(call_title(call)) {
                tests.push(SideTest {
                    block,
                    title,
                    lines: Vec::new(),
                    ids: BTreeSet::new(),
                });
                current = tests.last_mut();
                test_indent = indent;
            }
        }
        let Some(test) = current.as_mut() else {
            continue;
        };
        if !line.is_empty() && !old.contains(line) {
            test.lines.push(line);
            identifiers(line, &mut test.ids);
        }
        // A deeper closing line can belong to a nested callback.
        let inline = declaration.is_some() && line.trim_end_matches(';').ends_with(')');
        if inline || (indent <= test_indent && line.starts_with("})")) {
            current = None;
        }
    }
    tests.retain(|test| !test.ids.is_empty());
    tests
}

fn call_title(args: &str) -> Option<&str> {
    let mut chars = args.trim_start().chars();
    let quote = chars.next()?;
    if !matches!(quote, '\'' | '"' | '`') {
        return None;
    }
    let title = chars.as_str();
    let mut chars = title.char_indices();
    while let Some((i, c)) = chars.next() {
        if c == quote {
            return title.get(..i);
        }
        if c == '\\' {
            chars.next();
        }
    }
    None
}
