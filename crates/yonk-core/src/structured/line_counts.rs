//! The count of lines of `merge/lines_kept.rs` for the files of this module: the
//! blocks it needs to tell a line that a side deleted from one that it wrote anew.
//!
//! Measured on merges that git conflicts on and a driver here merges clean: about
//! 2,500 from 20 public repositories and 4,900 made from the histories of their
//! lockfiles and manifests, each side order counted. It was wrong to speak for one changelog, so
//! those are not counted, and for a `go.mod` directive that a side wrote in
//! parentheses, which [`without_directive`] allows.

use super::Format;
use crate::merge::lines_kept::{kept_in_blocks, Block};
use std::collections::HashMap;

/// Whether `merged`, a clean merge of `sides` (base, ours and theirs), has every
/// line as often as they allow. Changelogs are not counted: see [`super::changelog`].
pub(super) fn kept(format: Format, sides: [&str; 3], merged: &str) -> bool {
    let bare = match format {
        Format::Changelog => return true,
        Format::GoMod => without_directive,
        Format::NpmLock => without_attribute,
        _ => without_comma,
    };
    kept_in_blocks(sides, merged, bare, |text| blocks(format, text))
}

/// A last member or element has no comma, so one at the end doesn't count.
fn without_comma(line: &str) -> &str {
    line.trim().trim_end_matches(',')
}

/// `replace a => b` is `a => b` in a `replace (...)` block.
fn without_directive(line: &str) -> &str {
    let line = line.trim();
    let directives = ["require", "replace", "exclude", "retract"];
    let rest = directives.iter().find_map(|d| line.strip_prefix(d));
    rest.filter(|rest| rest.starts_with([' ', '\t', '(']))
        .map_or(line, str::trim)
}

/// Nothing for a line that npm writes for any package, and that a newer npm adds
/// to all of them: one package may get it while another one that had it goes.
fn without_attribute(line: &str) -> &str {
    let line = without_comma(line);
    let key = line.strip_prefix('"').and_then(|l| l.split_once("\":"));
    match key {
        Some((
            "dev" | "devOptional" | "optional" | "peer" | "inBundle" | "extraneous" | "license"
            | "hasInstallScript" | "deprecated" | "engines" | "node" | "funding" | "type" | "url",
            _,
        )) => "",
        _ => line,
    }
}

/// The blocks of one version of a file.
fn blocks(format: Format, text: &str) -> Vec<Block> {
    let lines: Vec<&str> = text.lines().collect();
    let found = match format {
        Format::Toml | Format::TomlLock(_) => tables(&lines),
        Format::Markdown | Format::Changelog => sections(&lines),
        _ => indented(&lines),
    };
    named(&lines, found)
}

/// A block without its name: its lines and how deep it is.
struct Found {
    start: usize,
    end: usize,
    depth: usize,
}

/// Tables, each up to the next header. `[package.source]` under `[[package]]`
/// is a part of that package.
fn tables(lines: &[&str]) -> Vec<Found> {
    let mut out: Vec<Found> = Vec::new();
    // The last `[[name]]`, and the last table.
    let mut list: Option<(usize, &str)> = None;
    let mut last: Option<usize> = None;
    for (i, line) in lines.iter().enumerate() {
        let Some(name) = line.strip_prefix('[') else {
            continue;
        };
        let (many, name) = match name.strip_prefix('[') {
            Some(name) => (true, name),
            None => (false, name),
        };
        let name = name.split(']').next().unwrap_or(name);
        // The closing bracket of a list is no header, nor is an element.
        if name.is_empty() || line.ends_with(',') {
            continue;
        }
        let inside = |l: &(usize, &str)| {
            let rest = name.strip_prefix(l.1);
            rest.is_some_and(|rest| rest.starts_with('.'))
        };
        let parent = list.filter(inside);
        if let Some(last) = last.and_then(|at| out.get_mut(at)) {
            last.end = i;
        }
        match parent {
            Some((at, _)) => {
                if let Some(parent) = out.get_mut(at) {
                    parent.end = lines.len();
                }
            }
            None => {
                if let Some(ended) = list.take().and_then(|(at, _)| out.get_mut(at)) {
                    ended.end = i;
                }
            }
        }
        if many && parent.is_none() {
            list = Some((out.len(), name));
        }
        last = Some(out.len());
        out.push(Found {
            start: i,
            end: lines.len(),
            depth: usize::from(parent.is_some()),
        });
    }
    out
}

/// What stands under each heading, with the headings below it.
fn sections(lines: &[&str]) -> Vec<Found> {
    let level = |line: &str| match line.bytes().take_while(|b| *b == b'#').count() {
        n @ 1..=6 if line[n..].starts_with(' ') => Some(n),
        _ => None,
    };
    nested(lines.iter().map(|l| level(l)), lines.len())
}

/// The nested blocks for the level of each header, `None` for another line.
fn nested(levels: impl Iterator<Item = Option<usize>>, len: usize) -> Vec<Found> {
    let mut out: Vec<Found> = Vec::new();
    let mut open: Vec<(usize, usize)> = Vec::new();
    for (i, level) in levels.enumerate() {
        let Some(level) = level else { continue };
        while let Some(&(above, at)) = open.last() {
            if above < level {
                break;
            }
            out[at].end = i;
            open.pop();
        }
        out.push(Found {
            start: i,
            end: len,
            depth: open.len(),
        });
        open.push((level, out.len() - 1));
    }
    out
}

/// Each line that has deeper ones below it, with these: a key, a list item, an
/// object or an element. The line that closes a bracket is a part of it.
fn indented(lines: &[&str]) -> Vec<Found> {
    let mut out: Vec<Found> = Vec::new();
    // The level and the number of each line that may begin a block.
    let mut open: Vec<(usize, usize, usize)> = Vec::new();
    let mut end = 0;
    for (i, line) in lines.iter().enumerate() {
        let code = line.trim_start();
        if code.is_empty() || code.starts_with('#') {
            continue;
        }
        let item = code.starts_with("- ") || code == "-";
        // YAML may write the items of a list as deep as the key above them.
        let level = 2 * (line.len() - code.len()) + usize::from(item);
        let closes = code.starts_with(['}', ']', ')']) || code.starts_with("</");
        while let Some(&(above, start, depth)) = open.last() {
            if above < level {
                break;
            }
            let closed = closes && above == level;
            let end = if closed { i + 1 } else { end };
            if end > start + 1 {
                out.push(Found { start, end, depth });
            }
            open.pop();
        }
        end = i + 1;
        if !closes {
            open.push((level, i, open.len()));
        }
    }
    while let Some((_, start, depth)) = open.pop() {
        if end > start + 1 {
            out.push(Found { start, end, depth });
        }
    }
    out.sort_by_key(|b| (b.start, b.depth));
    out
}

/// Names each block after its first line, below the name of the block around it.
/// One whose first line says nothing, such as `{` or `[[package]]`, also takes
/// the line below it, and the next one too if another has the same name.
fn named(lines: &[&str], found: Vec<Found>) -> Vec<Block> {
    // The name, and the number of the line that has it.
    let own = |b: &Found, more: usize| -> (String, usize) {
        let all = lines.get(b.start..b.end).unwrap_or_default();
        let head = all.first().map_or("", |l| l.trim());
        let tag = head.starts_with('<') && !head.contains('=');
        let list = head.starts_with("[[");
        let silent = tag || list || !head.contains(|c: char| c.is_alphanumeric());
        let below = if tag { more + 1 } else { more };
        let taken = if silent { below } else { 0 };
        let bare = |l: &&str| l.trim().trim_end_matches(',').to_owned();
        let name = all.iter().take(1 + taken).map(bare).collect();
        (name, b.start + usize::from(silent && b.end > b.start + 1))
    };
    let mut out: Vec<Block> = Vec::with_capacity(found.len());
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut around: Vec<usize> = Vec::new();
    for block in &found {
        around.truncate(block.depth);
        while around
            .last()
            .is_some_and(|&at| out[at].lines.end <= block.start)
        {
            around.pop();
        }
        let above = around.last().map_or("", |&at| out[at].name.as_str());
        let (first, header) = own(block, 1);
        let mut name = format!("{above}\n{first}");
        if seen.contains_key(&name) {
            name = format!("{above}\n{}", own(block, 2).0);
        }
        let n = seen.entry(name.clone()).or_default();
        *n += 1;
        if *n > 1 {
            name = format!("{name}\n{n}");
        }
        around.push(out.len());
        out.push(Block {
            name,
            lines: block.start..block.end,
            header,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::{format_for, refuse_line_counts};
    use super::*;
    use crate::merge::{FallbackReason, MergeOptions, MergeOutcome, MergeReport, MergeStrategy};
    use std::path::Path;

    /// What the driver of `path` gives when its merge is `text`.
    fn checked(path: &str, sides: [&str; 3], text: &str) -> MergeReport {
        let report = MergeReport {
            outcome: MergeOutcome::Clean(text.to_owned()),
            strategy: MergeStrategy::Entity,
            entities: None,
            import_sets: 0,
            line_conflicts: None,
            breaks: 0,
            refused_clean: false,
            config_clash: None,
            config_break: None,
            git_text_taken: false,
        };
        refuse_line_counts(Path::new(path), sides, &MergeOptions::default(), report)
    }

    /// One side deletes `gone`, the other changes the line after it. A result
    /// that has the line again, or the changed one twice, is git's conflict, and
    /// the right one stays.
    #[test]
    fn each_driver_gives_gits_conflict_for_a_line_that_is_back() {
        #[rustfmt::skip]
        let cases = [
            ("package.json", "{\n  \"scripts\": {\n", "    \"build\": \"tsc\",\n", "    \"test\": \"jest\"\n", "    \"test\": \"vitest\"\n", "  }\n}\n"),
            ("package-lock.json", "{\n  \"packages\": {\n    \"node_modules/a\": {\n", "      \"version\": \"1.0.0\",\n", "      \"resolved\": \"https://x/a-1\"\n", "      \"resolved\": \"https://y/a-1\"\n", "    }\n  }\n}\n"),
            ("tsconfig.json", "{\n  \"compilerOptions\": {\n", "    \"strict\": true,\n", "    \"target\": \"es5\"\n", "    \"target\": \"es2022\"\n", "  }\n}\n"),
            ("pnpm-lock.yaml", "packages:\n  /a@1.0.0:\n", "    resolution: {integrity: one}\n", "    engines: {node: '>=8'}\n", "    engines: {node: '>=9'}\n", "    dev: true\n"),
            ("go.sum", "", "a.b/c v1.0.0 h1:one=\n", "a.b/c v1.1.0 h1:two=\n", "a.b/c v1.2.0 h1:six=\n", "a.b/d v1.0.0 h1:ten=\n"),
            ("go.mod", "module m\n\nrequire (\n", "\ta.b/c v1.0.0\n", "\ta.b/d v1.0.0\n", "\ta.b/d v1.1.0\n", ")\n"),
            ("Cargo.lock", "[[package]]\nname = \"a\"\n", "version = \"1.0.0\"\n", "source = \"one\"\n", "source = \"two\"\n", "checksum = \"abc\"\n"),
            ("uv.lock", "[[package]]\nname = \"a\"\n", "version = \"1.0.0\"\n", "source = \"one\"\n", "source = \"two\"\n", "sdist = \"abc\"\n"),
            ("poetry.lock", "[[package]]\nname = \"a\"\n", "version = \"1.0.0\"\n", "optional = false\n", "optional = true\n", "files = \"abc\"\n"),
            ("Cargo.toml", "[package]\n", "name = \"a\"\n", "version = \"1.0.0\"\n", "version = \"1.1.0\"\n", "edition = \"2021\"\n"),
            ("yarn.lock", "a@^1.0.0:\n", "  version \"1.0.0\"\n", "  resolved \"https://x/a\"\n", "  resolved \"https://y/a\"\n", "  integrity one\n"),
            ("bun.lock", "{\n  \"packages\": {\n", "    \"a\": [\"a@1.0.0\", \"\", {}, \"one\"],\n", "    \"b\": [\"b@1.0.0\", \"\", {}, \"two\"],\n", "    \"b\": [\"b@1.1.0\", \"\", {}, \"six\"],\n", "  }\n}\n"),
            ("README.md", "# Title\n\n", "The first line.\n", "The second line.\n", "The other line.\n", "The last line.\n"),
            ("requirements.txt", "", "alpha==1.0.0\n", "bravo==1.0.0\n", "bravo==1.1.0\n", "delta==1.0.0\n"),
            (".gitignore", "", "/target\n", "/dist-old\n", "/dist-new\n", "/vendor\n"),
            ("pom.xml", "<dependencies>\n  <dependency>\n", "    <groupId>a.b</groupId>\n", "    <version>1.0</version>\n", "    <version>1.1</version>\n", "  </dependency>\n</dependencies>\n"),
            (".github/workflows/ci.yml", "jobs:\n  test:\n    steps:\n", "      - run: make lint\n", "      - run: make test\n", "      - run: make check\n", "      - run: make done\n"),
            ("compose.yaml", "services:\n  web:\n", "    image: nginx:1\n", "    command: serve\n", "    command: start\n", "    restart: always\n"),
            (".pre-commit-config.yaml", "repos:\n  - repo: https://x/a\n    hooks:\n", "      - id: ruff\n", "      - id: black\n", "      - id: isort\n", "      - id: flake8\n"),
            ("words.txt", "", "alpha one\n", "bravo one\n", "bravo two\n", "delta one\n"),
            ("schema.prisma", "model A {\n", "  name String\n", "  size Int\n", "  size Float\n", "  code String\n}\n"),
            ("config.yaml", "server:\n", "  host: one\n", "  port: 8080\n", "  port: 9090\n", "  path: /data\n"),
        ];
        for (path, above, gone, old, new, below) in cases {
            assert!(format_for(Path::new(path)).is_some(), "{path}");
            let base = [above, gone, old, below].concat();
            let deleted = [above, old, below].concat();
            let changed = [above, gone, new, below].concat();
            let right = [above, new, below].concat();
            let twice = [above, new, new, below].concat();
            for (ours, theirs) in [(&deleted, &changed), (&changed, &deleted)] {
                let sides = [base.as_str(), ours, theirs];
                let kept = checked(path, sides, &right);
                assert_eq!(kept.outcome, MergeOutcome::Clean(right.clone()), "{path}");
                let refused = checked(path, sides, &changed);
                let reason = MergeStrategy::Line(FallbackReason::LinesNotKept);
                assert_eq!(refused.strategy, reason, "{path}");
                let MergeOutcome::Conflict { merged, conflicts } = refused.outcome else {
                    panic!("{path}: clean");
                };
                assert!(conflicts == 1 && merged.contains("<<<<<<<"), "{path}");
                // The line that only one side wrote may stand there once.
                let refused = checked(path, sides, &twice);
                assert_eq!(refused.strategy, reason, "{path}: twice");
            }
        }
    }

    /// Right merges whose plain counts look wrong. Base, a side that no longer
    /// has base's line as it was; the other side and the result are base's.
    #[test]
    fn a_line_written_in_another_way_is_not_deleted() {
        #[rustfmt::skip]
        let cases = [
            (Format::GoMod, "replace a.b/c => ../c\n", "replace (\n\ta.b/c => ../c\n\ta.b/d => ../d\n)\n", true),
            (Format::GoMod, "replace a.b/c => ../c\n", "replace (\n\ta.b/d => ../d\n)\n", false),
            (Format::JsonConfig, "{\n  \"a\": [{\"b\": 1, \"c\": 2}]\n}\n", "{\n  \"a\": [\n    {\n      \"b\": 1,\n      \"c\": 2\n    }\n  ]\n}\n", true),
            (Format::JsonConfig, "{\n  \"a\": [{\"b\": 1, \"c\": 2}]\n}\n", "{\n  \"a\": [\n    {\n      \"b\": 1\n    }\n  ]\n}\n", false),
            (Format::Toml, "deps = [\n  \"first\",\n  \"second\",\n]\n", "deps = [\"first\", \"second\"]\n", true),
            (Format::Toml, "deps = [\"first\", \"second\"]\n", "deps = [\n  \"first\",\n  \"second\",\n]\n", true),
            (Format::Toml, "deps = [\n  \"first\",\n  \"second\",\n]\n", "deps = [\"first\"]\n", false),
            (Format::Changelog, "- The first entry.\n", "", true),
        ];
        for (format, base, side, want) in cases {
            for sides in [[base, side, base], [base, base, side]] {
                assert_eq!(kept(format, sides, base), want, "{format:?} {side}");
            }
        }
    }

    /// Both remove package b; one of them adds a package with b's own line.
    #[test]
    fn a_line_of_a_new_block_is_not_one_of_a_deleted_block() {
        let package = |name: &str, version: &str| {
            format!(
                "[[package]]\nname = \"{name}\"\nversion = \"{version}\"\nsource = \"{name}\"\n\n"
            )
        };
        let [a, b, z] = ["a", "b", "z"].map(|name| package(name, "1.0.0"));
        let base = [&*a, &b, &z].concat();
        let ours = [&*a, &package("c", "1.0.0"), &z].concat();
        let theirs = [&*a, &z].concat();
        let lock = format_for(Path::new("Cargo.lock")).unwrap();
        for sides in [[&*base, &ours, &theirs], [&*base, &theirs, &ours]] {
            assert!(kept(lock, sides, &ours));
            assert!(!kept(lock, sides, &base));
        }
    }

    #[test]
    fn blocks_are_named_after_what_is_in_them() {
        let names = |format, text: &str| -> Vec<(String, std::ops::Range<usize>)> {
            let blocks = blocks(format, text).into_iter();
            blocks
                .map(|b| (b.name.replace('\n', "|"), b.lines))
                .collect()
        };
        let lock = "[[package]]\nname = \"a\"\nversion = \"1\"\n[package.extras]\nb = 1\n[[package]]\nname = \"a\"\nversion = \"2\"\n";
        let flavor = super::super::toml_lock::Flavor::Poetry;
        assert_eq!(
            names(Format::TomlLock(flavor), lock),
            [
                ("|[[package]]name = \"a\"".to_owned(), 0..5),
                ("|[[package]]name = \"a\"|[package.extras]".to_owned(), 3..5),
                ("|[[package]]name = \"a\"version = \"2\"".to_owned(), 5..8),
            ]
        );
        let yaml = "repos:\n- repo: a\n  hooks:\n  - id: x\n\n# b\n- repo: b\n  rev: 1\nci: 1\n";
        assert_eq!(
            names(Format::PreCommit, yaml),
            [
                ("|repos:".to_owned(), 0..8),
                ("|repos:|- repo: a".to_owned(), 1..4),
                ("|repos:|- repo: a|hooks:".to_owned(), 2..4),
                ("|repos:|- repo: b".to_owned(), 6..8),
            ]
        );
        let json = "{\n  \"a\": [\n    {\n      \"b\": 1\n    }\n  ]\n}\n";
        let found = names(Format::JsonConfig, json);
        let lines: Vec<_> = found.into_iter().map(|(_, lines)| lines).collect();
        assert_eq!(lines, [0..7, 1..6, 2..5]);
        let text = "# A\none\n## B\ntwo\n# C\n";
        let found = names(Format::Markdown, text);
        let lines: Vec<_> = found.into_iter().map(|(_, lines)| lines).collect();
        assert_eq!(lines, [0..4, 2..4, 4..5]);
    }
}
