//! Which merge driver wins for a file when the repo's own `.gitattributes`
//! already names one (beads yonk-m7lb, yonk-9m6a). Shared by `yonk setup`
//! (its block) and the bench replay (its attribute tree), so the two cannot
//! drift.
//!
//! The decision (see `docs/ARCHITECTURE.md`, "Which files reach the driver"):
//! Yonk's lines go after the repo's lines in the root attributes file, so
//! they win over the repo's `merge=text`, plain `merge` and `!merge`: those
//! only ask for git's line merge, which Yonk refines. Two kinds of line are
//! the repo's own choice and are kept, repeated after Yonk's lines so they
//! still win for their paths:
//!
//! - an explicit `merge=<driver>` naming union or a custom driver;
//! - `-merge` and `merge=binary` (also through a macro such as `binary`):
//!   the repo said "never merge this file, always conflict" (yonk-9m6a).
//!   nestjs marks `package-lock.json -merge`; Yonk once merged it key by
//!   key and produced a lockfile `npm ci` rejects (one side's package.json
//!   bump without its lockfile update), a false clean merge. A repo that
//!   asks for a conflict gets one, as with plain git.
//!
//! A kept line is repeated only while it is the repo's last word for every
//! path it can match. When a later line of the file hands `merge` back to
//! git's line merge with a pattern that may overlap it (`*.rst merge=union`,
//! then `CHANGES.rst merge=text`), the earlier line is not repeated, and
//! Yonk's line wins for the files it routes. Overlap is decided on the last
//! path component, exactly for patterns made of literals and `*`, and
//! assumed for anything else (`?`, `[...]`, a quoted pattern).

use super::replay::yonk_attr_text;

/// How one attributes line sets `merge`.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Effect {
    /// The repo's own choice, kept: `merge=union` or a custom driver, or
    /// `-merge` / `merge=binary` (always conflict). Holds the attribute as
    /// it is repeated after Yonk's lines (`merge=union`, `-merge`,
    /// `merge=binary`).
    Kept(String),
    /// `merge=yonk`.
    Yonk,
    /// `merge`, `!merge`, `merge=text`, `merge=` (or a macro that sets one
    /// of them): git's line merge, which Yonk's lines override.
    Builtin,
}

/// One line of the file that sets `merge`.
#[derive(Debug)]
struct Line {
    pattern: String,
    effect: Effect,
    /// For a [`Effect::Kept`] line: still the last word for its paths.
    kept: bool,
}

/// What an attributes file says about `merge`, as Yonk reads it.
#[derive(Debug, Default)]
pub struct MergeAttrs {
    lines: Vec<Line>,
}

impl MergeAttrs {
    /// Reads the root (or global) attributes file `text`. Macro definitions
    /// (`[attr]name ...`) are honoured, as git honours them in these files.
    pub fn parse(text: &str) -> MergeAttrs {
        let mut macros: Vec<(String, Effect)> =
            vec![("binary".to_owned(), Effect::Kept("-merge".to_owned()))];
        let mut lines: Vec<Line> = Vec::new();
        for raw in text.lines() {
            let Some((pattern, rest)) = split_line(raw) else {
                continue;
            };
            let effect = line_effect(rest, &macros);
            if let Some(name) = pattern.strip_prefix("[attr]") {
                if let Some(effect) = effect {
                    macros.retain(|(n, _)| n != name);
                    macros.push((name.to_owned(), effect));
                }
                continue;
            }
            // git ignores negative patterns in attributes files.
            let (Some(effect), false) = (effect, pattern.starts_with('!')) else {
                continue;
            };
            if !matches!(effect, Effect::Kept(_)) {
                for earlier in lines.iter_mut() {
                    if earlier.kept && may_overlap(&earlier.pattern, pattern) {
                        earlier.kept = false;
                    }
                }
            }
            lines.push(Line {
                pattern: pattern.to_owned(),
                kept: matches!(effect, Effect::Kept(_)),
                effect,
            });
        }
        MergeAttrs { lines }
    }

    /// The repo's kept lines to repeat after Yonk's lines, in file order,
    /// one `<pattern> <setting>` line each (`CHANGES.rst merge=union`,
    /// `package-lock.json -merge`).
    pub fn kept_lines(&self) -> String {
        let mut out = String::new();
        for line in &self.lines {
            if let (true, Effect::Kept(setting)) = (line.kept, &line.effect) {
                out.push_str(&line.pattern);
                out.push(' ');
                out.push_str(setting);
                out.push('\n');
            }
        }
        out
    }

    /// On git without `--attr-source` (older than 2.42) the repo's in-tree
    /// lines outrank Yonk's temp attributes file, so a line that sets `merge`
    /// keeps Yonk out of a file `yonk setup` would route to it, unless the
    /// line is a kept line (or `merge=yonk` itself). Returns the first
    /// of `paths` (the files both sides of a merge changed) where that can
    /// happen, so the replay can skip the merge instead of counting it
    /// differently from git 2.42+. Conservative: a line whose pattern only
    /// may match the path counts.
    pub fn differs_without_attr_source<'a>(
        &self,
        paths: impl IntoIterator<Item = &'a str>,
    ) -> Option<&'a str> {
        let overriding: Vec<&str> = self
            .lines
            .iter()
            .filter(|line| match line.effect {
                Effect::Yonk => false,
                Effect::Kept(_) => !line.kept,
                Effect::Builtin => true,
            })
            .map(|line| line.pattern.as_str())
            .collect();
        if overriding.is_empty() {
            return None;
        }
        paths.into_iter().find(|path| {
            super::replay::routed_to_yonk(path) && overriding.iter().any(|p| may_match(p, path))
        })
    }
}

/// Whether `pattern` may match `path`: its last component against the
/// path's file name, exact for literals and `*`, `true` for anything else.
fn may_match(pattern: &str, path: &str) -> bool {
    let Some(toks) = last_component(pattern) else {
        return true;
    };
    let name: Vec<char> = path.rsplit('/').next().unwrap_or(path).chars().collect();
    glob_match(&toks, &name)
}

/// The lines Yonk adds after a root attributes file whose text is `orig`:
/// Yonk's routing lines, then the repo's kept lines (if any) under a
/// comment. `yonk setup` writes this into its block; the bench appends it to
/// the root `.gitattributes` of its attribute tree.
pub fn yonk_lines_for(orig: &str) -> String {
    let mut out = yonk_attr_text();
    let kept = MergeAttrs::parse(orig).kept_lines();
    if !kept.is_empty() {
        out.push_str("# the repo's own merge settings above win over Yonk\n");
        out.push_str(&kept);
    }
    out
}

/// Splits an attributes line into its pattern (as written, quotes included)
/// and the rest. `None` for a blank line, a comment or a broken quote.
fn split_line(line: &str) -> Option<(&str, &str)> {
    let line = line.trim_start_matches([' ', '\t', '\r']);
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    if line.starts_with('"') {
        let bytes = line.as_bytes();
        let mut i = 1;
        while i < bytes.len() {
            match bytes[i] {
                b'\\' => i += 2,
                b'"' => return Some((&line[..=i], &line[i + 1..])),
                _ => i += 1,
            }
        }
        return None;
    }
    let end = line.find([' ', '\t', '\r']).unwrap_or(line.len());
    Some((&line[..end], &line[end..]))
}

/// The `merge` setting of a line's attributes: the last one wins, as in git.
fn line_effect(rest: &str, macros: &[(String, Effect)]) -> Option<Effect> {
    rest.split_whitespace()
        .rev()
        .find_map(|tok| token_effect(tok, macros))
}

fn token_effect(tok: &str, macros: &[(String, Effect)]) -> Option<Effect> {
    match tok {
        "merge" | "!merge" => return Some(Effect::Builtin),
        "-merge" => return Some(Effect::Kept("-merge".to_owned())),
        _ => {}
    }
    if let Some(value) = tok.strip_prefix("merge=") {
        return Some(match value {
            "yonk" => Effect::Yonk,
            "text" | "" => Effect::Builtin,
            driver => Effect::Kept(format!("merge={driver}")),
        });
    }
    // A set macro sets what it lists (an unset one does not).
    macros
        .iter()
        .rev()
        .find(|(name, _)| name == tok)
        .map(|(_, e)| e.clone())
}

/// One piece of a glob's last path component.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tok {
    Lit(char),
    Star,
}

/// The last path component of `pattern` as literals and `*`; `None` when it
/// holds anything else (`?`, `[`, a quote) or is empty (a directory pattern).
fn last_component(pattern: &str) -> Option<Vec<Tok>> {
    if pattern.starts_with('"') {
        return None;
    }
    let last = pattern.rsplit('/').next().unwrap_or(pattern);
    if last.is_empty() {
        return None;
    }
    let mut toks = Vec::with_capacity(last.len());
    let mut chars = last.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => toks.push(Tok::Lit(chars.next()?)),
            '?' | '[' => return None,
            '*' => {
                if toks.last() != Some(&Tok::Star) {
                    toks.push(Tok::Star);
                }
            }
            c => toks.push(Tok::Lit(c)),
        }
    }
    Some(toks)
}

/// Whether some path can match both patterns: exact for literals and `*`
/// in the last component, `true` (overlap assumed) otherwise. Two paths that
/// match differ in nothing but the directories before the last component,
/// so disjoint last components make the patterns disjoint.
fn may_overlap(a: &str, b: &str) -> bool {
    let (Some(a), Some(b)) = (last_component(a), last_component(b)) else {
        return true;
    };
    let a_star = a.contains(&Tok::Star);
    let b_star = b.contains(&Tok::Star);
    let literal = |t: &[Tok]| -> Vec<char> {
        t.iter()
            .filter_map(|t| match t {
                Tok::Lit(c) => Some(*c),
                Tok::Star => None,
            })
            .collect()
    };
    match (a_star, b_star) {
        (false, false) => a == b,
        (true, false) => glob_match(&a, &literal(&b)),
        (false, true) => glob_match(&b, &literal(&a)),
        (true, true) => {
            // Both have a `*`: some name matches both exactly when one
            // literal prefix extends the other, and so do the suffixes.
            let prefix =
                |t: &[Tok]| literal(&t[..t.iter().position(|x| *x == Tok::Star).unwrap_or(0)]);
            let suffix = |t: &[Tok]| {
                let last = t.iter().rposition(|x| *x == Tok::Star).map_or(0, |i| i + 1);
                literal(&t[last..])
            };
            let (pa, pb) = (prefix(&a), prefix(&b));
            let (sa, sb) = (suffix(&a), suffix(&b));
            (pa.starts_with(&pb) || pb.starts_with(&pa)) && (sa.ends_with(&sb) || sb.ends_with(&sa))
        }
    }
}

/// Whether `glob` (literals and `*`) matches all of `name`.
fn glob_match(glob: &[Tok], name: &[char]) -> bool {
    let (mut g, mut n) = (0, 0);
    let mut back: Option<(usize, usize)> = None;
    while n < name.len() {
        match glob.get(g) {
            Some(Tok::Star) => {
                back = Some((g, n));
                g += 1;
            }
            Some(Tok::Lit(c)) if *c == name[n] => {
                g += 1;
                n += 1;
            }
            _ => match back {
                Some((bg, bn)) => {
                    g = bg + 1;
                    n = bn + 1;
                    back = Some((bg, bn + 1));
                }
                None => return false,
            },
        }
    }
    glob[g..].iter().all(|t| *t == Tok::Star)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kept_lines_table() {
        let cases: &[(&str, &str, &str)] = &[
            (
                "flask",
                "CHANGES.rst merge=union\n",
                "CHANGES.rst merge=union\n",
            ),
            (
                "custom driver",
                "*.lock merge=npm-merge-driver\n",
                "*.lock merge=npm-merge-driver\n",
            ),
            // yonk-9m6a: the repo asked for a conflict, so it keeps one.
            (
                "unset is kept",
                "package-lock.json -diff -merge\n",
                "package-lock.json -merge\n",
            ),
            (
                "binary macro is kept as -merge",
                "pnpm-lock.yaml binary\n",
                "pnpm-lock.yaml -merge\n",
            ),
            (
                "merge=binary is kept",
                "b merge=binary\n",
                "b merge=binary\n",
            ),
            (
                "line merge settings are overridden",
                "a merge=text\nc merge\nd !merge\ne merge=\n",
                "",
            ),
            (
                "user macro setting -merge",
                "[attr]lock -merge\nyarn.lock lock\n",
                "yarn.lock -merge\n",
            ),
            (
                "unset then handed back to the line merge",
                "*.json -merge\npackage.json merge=text\n",
                "",
            ),
            (
                "unset after a driver keeps both, in order",
                "*.rst merge=union\nCHANGES.rst -merge\n",
                "*.rst merge=union\nCHANGES.rst -merge\n",
            ),
            ("merge=yonk", "*.ts merge=yonk\n", ""),
            ("no merge at all", "* text=auto\n*.png -diff\n", ""),
            (
                "comments and blanks",
                "# CHANGES.rst merge=union\n\n   \n",
                "",
            ),
            ("last token wins", "CHANGES.rst merge=union merge\n", ""),
            (
                "last token wins, unset",
                "CHANGES.rst merge=union -merge\n",
                "CHANGES.rst -merge\n",
            ),
            (
                "last token wins, driver",
                "CHANGES.rst -merge merge=union\n",
                "CHANGES.rst merge=union\n",
            ),
            (
                "same pattern overridden later",
                "CHANGES.rst merge=union\nCHANGES.rst merge=text\n",
                "",
            ),
            (
                "overlapping pattern overridden later",
                "*.rst merge=union\nCHANGES.rst !merge\n",
                "",
            ),
            (
                "disjoint later line keeps it",
                "CHANGES.rst merge=union\n*.png merge=text\n",
                "CHANGES.rst merge=union\n",
            ),
            (
                "later driver keeps both",
                "*.rst merge=union\nCHANGES.rst merge=mine\n",
                "*.rst merge=union\nCHANGES.rst merge=mine\n",
            ),
            (
                "user macro",
                "[attr]log merge=union\nCHANGES.rst log\n",
                "CHANGES.rst merge=union\n",
            ),
            ("macro alone is no line", "[attr]log merge=union\n", ""),
            ("negative pattern ignored", "!CHANGES.rst merge=union\n", ""),
            (
                "quoted and nested patterns kept verbatim",
                "\"my file.md\" merge=union\ndocs/CHANGES.rst\tmerge=union\r\n",
                "\"my file.md\" merge=union\ndocs/CHANGES.rst merge=union\n",
            ),
            ("broken quote skipped", "\"CHANGES.rst merge=union\n", ""),
        ];
        for (name, text, want) in cases {
            assert_eq!(MergeAttrs::parse(text).kept_lines(), *want, "{name}");
        }
    }

    #[test]
    fn may_overlap_table() {
        let cases: &[(&str, &str, bool)] = &[
            ("CHANGES.rst", "CHANGES.rst", true),
            ("CHANGES.rst", "CHANGELOG*", false),
            ("CHANGES.rst", "CHANGES*", true),
            ("*.rst", "CHANGES.rst", true),
            ("*.png", "*.ts", false),
            ("*.png", "CHANGES*", true), // CHANGES.png
            ("a*", "b*", false),
            ("*x", "*y", false),
            ("a*b", "*c*", true),
            ("docs/CHANGES.rst", "CHANGES*", true),
            ("docs/*.png", "*.ts", false),
            ("dir/", "*.ts", true),
            ("we?rd", "*.ts", true),
            ("\"x y\"", "*.ts", true),
            ("\\#hash", "#hash", true),
            ("\\#hash", "*.ts", false),
            ("package-lock.json", "package-lock.json", true),
            ("package-lock.json", "*.json", true),
            ("Dockerfile.*", "*.dev", true),
            ("BUILD", "BUILD.bazel", false),
        ];
        for (a, b, want) in cases {
            assert_eq!(may_overlap(a, b), *want, "{a} vs {b}");
            assert_eq!(may_overlap(b, a), *want, "{b} vs {a}");
        }
    }

    #[test]
    fn differs_without_attr_source_table() {
        let paths = [
            "src/a.ts",
            "logo.png",
            "package-lock.json",
            "web/yarn.lock",
            "CHANGES.rst",
        ];
        let cases: &[(&str, Option<&str>)] = &[
            ("", None),
            ("* text=auto\n*.png binary\n*.jpg -merge\n", None),
            // yonk-9m6a: kept, so they win with or without --attr-source.
            ("package-lock.json -diff -merge\n", None),
            ("*.ts binary\n", None),
            ("[attr]lock -merge\nyarn.lock lock\n", None),
            ("*.rst merge=union\nCHANGES.rst -merge\n", None),
            ("package-lock.json merge=text\n", Some("package-lock.json")),
            ("*.ts merge\n", Some("src/a.ts")),
            ("*.ts -merge\nsrc/a.ts !merge\n", Some("src/a.ts")),
            ("CHANGES.rst merge=union\n", None),
            ("*.ts merge=custom\n", None),
            ("*.ts merge=yonk\n", None),
            (
                "*.rst merge=union\nCHANGES.rst merge=text\n",
                Some("CHANGES.rst"),
            ),
            ("[attr]lm merge=text\nyarn.lock lm\n", Some("web/yarn.lock")),
            ("docs/[ab].md merge=text\n", Some("src/a.ts")), // assumed to match
        ];
        for (text, want) in cases {
            let got = MergeAttrs::parse(text).differs_without_attr_source(paths);
            assert_eq!(got, *want, "{text:?}");
        }
    }

    #[test]
    fn yonk_lines_for_appends_kept_drivers_last() {
        assert_eq!(yonk_lines_for(""), yonk_attr_text());
        assert_eq!(yonk_lines_for("*.ts merge=text\n"), yonk_attr_text());
        let out = yonk_lines_for("CHANGES.rst merge=union\n");
        assert!(out.starts_with(&yonk_attr_text()), "{out}");
        assert!(out.ends_with("\nCHANGES.rst merge=union\n"), "{out}");
        // yonk-9m6a: nest's lockfile line stays the repo's last word.
        let out = yonk_lines_for("package-lock.json -diff -merge\n");
        assert!(out.starts_with(&yonk_attr_text()), "{out}");
        assert!(out.ends_with("\npackage-lock.json -merge\n"), "{out}");
    }
}
