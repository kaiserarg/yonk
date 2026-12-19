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

use std::cell::RefCell;
use std::collections::BTreeSet;

thread_local! {
    /// Short names of entities in conflict in other files of this git merge.
    static CONFLICTED_ELSEWHERE: RefCell<BTreeSet<String>> = const { RefCell::new(BTreeSet::new()) };
}

/// Run `f` with `names` (short names of entities in conflict in other files
/// of the same merge) visible to `conflicted_elsewhere`. Per thread, and
/// restored when `f` returns or unwinds, so scopes nest.
pub fn with_conflicted_elsewhere<R>(names: BTreeSet<String>, f: impl FnOnce() -> R) -> R {
    /// Puts the outer set back, also on unwind.
    struct Restore(BTreeSet<String>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let outer = std::mem::take(&mut self.0);
            CONFLICTED_ELSEWHERE.with(|c| *c.borrow_mut() = outer);
        }
    }
    let _restore = Restore(CONFLICTED_ELSEWHERE.with(|c| c.replace(names)));
    f()
}

/// Read the names set by `with_conflicted_elsewhere` (empty outside one).
pub(crate) fn conflicted_elsewhere<R>(f: impl FnOnce(&BTreeSet<String>) -> R) -> R {
    CONFLICTED_ELSEWHERE.with(|c| f(&c.borrow()))
}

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
    /// `link\t<path>\t<conflict path>\t<entity>\t<clean|kept>`.
    pub fn parse(text: &str) -> Option<RunLog> {
        let mut lines = text.lines();
        let key = lines.next()?.strip_prefix("key\t")?.to_owned();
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
                "conflict" => log.conflicts.push((path.to_owned(), rest.to_owned())),
                "clean" => log.clean.push((
                    path.to_owned(),
                    rest.split_whitespace().map(str::to_owned).collect(),
                )),
                "link" => {
                    let mut f = rest.splitn(3, '\t');
                    if let (Some(conflict), Some(entity), Some(how)) =
                        (f.next(), f.next(), f.next())
                    {
                        log.links.push(Link {
                            path: path.to_owned(),
                            conflict: conflict.to_owned(),
                            entity: entity.to_owned(),
                            kept_conflict: how == "kept",
                        });
                    }
                }
                _ => {}
            }
        }
        Some(log)
    }

    /// The log as [`RunLog::parse`] reads it. Tabs and newlines in paths or
    /// names (which git paths can hold) are replaced by spaces.
    pub fn render(&self) -> String {
        let clean = |s: &str| s.replace(['\t', '\n', '\r'], " ");
        let mut out = format!("key\t{}\n", clean(&self.key));
        for (path, name) in &self.conflicts {
            out.push_str(&format!("conflict\t{}\t{}\n", clean(path), clean(name)));
        }
        for (path, names) in &self.clean {
            out.push_str(&format!("clean\t{}\t{}\n", clean(path), names.join(" ")));
        }
        for l in &self.links {
            let how = if l.kept_conflict { "kept" } else { "clean" };
            out.push_str(&format!(
                "link\t{}\t{}\t{}\t{how}\n",
                clean(&l.path),
                clean(&l.conflict),
                clean(&l.entity)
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
/// comment. Identifiers start with a letter, `_` or `$`.
fn identifiers(line: &str, out: &mut BTreeSet<String>) {
    let mut chars = line.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' | '\'' | '`' => {
                // Skip to the closing quote, honouring backslash escapes.
                let mut escaped = false;
                for (_, d) in chars.by_ref() {
                    if escaped {
                        escaped = false;
                    } else if d == '\\' {
                        escaped = true;
                    } else if d == c {
                        break;
                    }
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
    fn conflicted_elsewhere_scopes_nest_and_restore() {
        assert!(conflicted_elsewhere(|n| n.is_empty()));
        with_conflicted_elsewhere(set(&["outer"]), || {
            with_conflicted_elsewhere(set(&["inner"]), || {
                assert!(conflicted_elsewhere(|n| n.contains("inner")));
            });
            assert!(conflicted_elsewhere(|n| n.contains("outer") && n.len() == 1));
        });
        assert!(conflicted_elsewhere(|n| n.is_empty()));
        let r = std::panic::catch_unwind(|| {
            with_conflicted_elsewhere(set(&["boom"]), || panic!("x"));
        });
        assert!(r.is_err());
        assert!(conflicted_elsewhere(|n| n.is_empty()));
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
        // Tabs in paths cannot shift the fields; a short link line is junk.
        let mut tabbed = RunLog::default();
        tabbed.add_link(link("a\tb.go", "main.go", "f", false));
        let back = RunLog::parse(&tabbed.render()).expect("parses");
        assert_eq!(back.links[0].path, "a b.go");
        assert_eq!(back.links[0].conflict, "main.go");
        let junk = format!("{}link\tx.go\tmain.go\n", log.render());
        assert_eq!(RunLog::parse(&junk), Some(log));
    }
}
