//! A Dockerfile build stage that one side renamed or removed, where the other
//! side added a use of it (bead yonk-1lp83.109).
//!
//! One side turns `FROM alpine AS build` into `AS builder`, the other adds
//! `COPY --from=build`. The two edits don't touch, so the merge is clean, but
//! Docker takes a name that is no stage for an image, and looks for `build` on
//! the registry. Reported as a [`FindingKind::BrokenReference`], once per lost
//! name, for `FROM build`, `COPY --from=build` and `RUN --mount=..,from=build`.
//! Stage names are compared without case.
//!
//! The name must be a stage in base and on the using side, declared above
//! every use that side added, and nowhere in the merge. The side that lost the
//! stage must not use the name itself: it was broken already, or means an
//! image. A line scanner reads the files; one with anything it can't read with
//! certainty gives no finding.
//!
//! Missed:
//! - files with a heredoc (or any other `<<`), an `# escape=` comment, an
//!   instruction Docker doesn't know (a template), or quotes in the flags of a
//!   `FROM`, `COPY` or `RUN`;
//! - stage numbers, and names with a variable;
//! - `ONBUILD` instructions;
//! - a stage that was only moved below its use, or whose name the merge still
//!   declares elsewhere;
//! - stages named outside the Dockerfile (`--target`, bake and Compose files).
//!
//! An image or directory that `--build-context` supplies under the lost name
//! can't be seen, so such a use would be reported although it builds.

use super::{FileVersions, Finding, FindingKind, MergeSide, MAX_FILE_BYTES};
use std::collections::BTreeSet;

const INSTRUCTIONS: [&str; 18] = [
    "ADD",
    "ARG",
    "CMD",
    "COPY",
    "ENTRYPOINT",
    "ENV",
    "EXPOSE",
    "FROM",
    "HEALTHCHECK",
    "LABEL",
    "MAINTAINER",
    "ONBUILD",
    "RUN",
    "SHELL",
    "STOPSIGNAL",
    "USER",
    "VOLUME",
    "WORKDIR",
];

/// A `FROM`, with its name in lower case.
struct Stage {
    name: Option<String>,
    image: String,
}

/// A name that is a stage or an image, where an instruction uses it.
struct Use {
    /// In lower case.
    name: String,
    /// The whole instruction, with single spaces.
    text: String,
    /// The part that names the stage, for the message.
    shown: String,
    /// Whether a stage above has the name.
    declared: bool,
}

#[derive(Default)]
struct Dockerfile {
    stages: Vec<Stage>,
    uses: Vec<Use>,
}

/// Push a finding onto `out` for each stage that one side renamed or removed
/// while the other side added a use of it.
pub(super) fn run(files: &[FileVersions], out: &mut Vec<Finding>) {
    for f in files {
        if is_dockerfile(f.path) && both_changed(f) {
            // `None`: something in the file can't be read with certainty.
            out.extend(check_file(f).unwrap_or_default());
        }
    }
}

fn is_dockerfile(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    ["Dockerfile", "Containerfile"].iter().any(|stem| {
        name.strip_prefix(stem)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
    }) || name.ends_with(".Dockerfile")
        || name.ends_with(".dockerfile")
}

fn both_changed(f: &FileVersions) -> bool {
    [f.base, f.ours, f.theirs, f.merged]
        .iter()
        .all(|t| !t.is_empty() && t.len() <= MAX_FILE_BYTES)
        && f.ours != f.base
        && f.theirs != f.base
        && f.ours != f.theirs
}

fn check_file(f: &FileVersions) -> Option<Vec<Finding>> {
    let base = parse(f.base)?;
    let ours = parse(f.ours)?;
    let theirs = parse(f.theirs)?;
    let sides = [
        (MergeSide::Ours, &ours, &theirs),
        (MergeSide::Theirs, &theirs, &ours),
    ]
    .map(|(side, remover, adder)| (side, remover, adder, lost(&base, remover, adder)));
    if sides.iter().all(|(.., names)| names.is_empty()) {
        return None;
    }

    let merged = parse(f.merged)?;
    let mut found = Vec::new();
    for (side, remover, adder, names) in sides {
        for name in names {
            if merged.declares(name) || remover.uses.iter().any(|u| u.name == name) {
                continue;
            }
            let mut uses = merged.uses.iter().filter(|u| u.name == name);
            let Some(used) = uses.find(|u| is_added(u, &base, adder)) else {
                continue;
            };
            let change = match new_name(name, &base, remover) {
                Some(new) => format!("renamed the stage `{name}` to `{new}`"),
                None => format!("removed the stage `{name}`"),
            };
            found.push(Finding {
                path: Some(f.path.to_string()),
                kind: FindingKind::BrokenReference,
                symbol: name.to_string(),
                side: Some(side),
                message: format!(
                    "{} {change}, but {} added `{}`",
                    side.name(),
                    side.other().name(),
                    used.shown,
                ),
            });
        }
    }
    Some(found)
}

/// The stages of base that `adder` still has and `remover` doesn't.
fn lost<'a>(base: &'a Dockerfile, remover: &Dockerfile, adder: &Dockerfile) -> BTreeSet<&'a str> {
    base.stages
        .iter()
        .filter_map(|s| s.name.as_deref())
        .filter(|name| adder.declares(name) && !remover.declares(name))
        .collect()
}

/// Whether `adder` has more instructions like `u` than base, all of them below
/// the stage they name.
fn is_added(u: &Use, base: &Dockerfile, adder: &Dockerfile) -> bool {
    adder.like(u).count() > base.like(u).count() && adder.like(u).all(|u| u.declared)
}

/// What `remover` calls the stage `name` of base, if it is certainly the same
/// stage: at the same place, from the same image, with a name new to the file.
fn new_name<'a>(name: &str, base: &Dockerfile, remover: &'a Dockerfile) -> Option<&'a str> {
    if base.stages.len() != remover.stages.len() {
        return None;
    }
    let at = |s: &Stage| s.name.as_deref() == Some(name);
    let i = base.stages.iter().position(at)?;
    let (old, new) = (base.stages.get(i)?, remover.stages.get(i)?);
    let renamed = new.name.as_deref()?;
    (old.image == new.image && !base.declares(renamed)).then_some(renamed)
}

impl Dockerfile {
    fn declares(&self, name: &str) -> bool {
        declares(&self.stages, name)
    }

    /// The uses of the same name in the same instruction as `u`.
    fn like<'a>(&'a self, u: &'a Use) -> impl Iterator<Item = &'a Use> {
        let same = move |x: &&Use| x.name == u.name && x.text == u.text;
        self.uses.iter().filter(same)
    }

    /// Read one instruction, its continuation lines joined. `None` if it can't
    /// be read with certainty.
    fn read(&mut self, instruction: &str) -> Option<()> {
        let mut words = instruction.split_whitespace().peekable();
        let Some(keyword) = words.next() else {
            return Some(());
        };
        let keyword = INSTRUCTIONS
            .into_iter()
            .find(|k| k.eq_ignore_ascii_case(keyword))?;
        if !matches!(keyword, "FROM" | "COPY" | "RUN") {
            return Some(());
        }
        let mut flags = Vec::new();
        while let Some(flag) = words.next_if(|w| w.starts_with("--")) {
            if flag == "--" {
                break;
            }
            flags.push(plain(flag)?);
        }
        match keyword {
            "FROM" => {
                let image = plain(words.next()?)?;
                let name = match (words.next(), words.next(), words.next()) {
                    (None, ..) => None,
                    (Some(word), Some(name), None)
                        if word.eq_ignore_ascii_case("as") && is_stage_name(name) =>
                    {
                        Some(name.to_ascii_lowercase())
                    }
                    _ => return None,
                };
                let above = self.stages.len();
                self.push_use(image, instruction, above, |n| format!("FROM {n}"));
                self.stages.push(Stage {
                    name,
                    image: image.to_string(),
                });
            }
            "COPY" => {
                // The stage the instruction is in can't be its source.
                let above = self.stages.len().saturating_sub(1);
                for name in flags.iter().filter_map(|f| f.strip_prefix("--from=")) {
                    self.push_use(name, instruction, above, |n| format!("COPY --from={n}"));
                }
            }
            _ => {
                let above = self.stages.len().saturating_sub(1);
                for mount in flags.iter().filter_map(|f| f.strip_prefix("--mount=")) {
                    let from = mount
                        .split(',')
                        .filter_map(|field| field.split_once('='))
                        .rfind(|(key, _)| key.eq_ignore_ascii_case("from"));
                    if let Some((_, name)) = from {
                        let shown = |n: &str| format!("RUN --mount=..,from={n}");
                        self.push_use(name, instruction, above, shown);
                    }
                }
            }
        }
        Some(())
    }

    /// Record a use of `name` that sees the first `above` stages, unless it
    /// can't be a stage's name (a number, a variable, `image:tag`).
    fn push_use(
        &mut self,
        name: &str,
        instruction: &str,
        above: usize,
        shown: impl Fn(&str) -> String,
    ) {
        if !is_stage_name(name) {
            return;
        }
        let lower = name.to_ascii_lowercase();
        let words: Vec<&str> = instruction.split_whitespace().collect();
        self.uses.push(Use {
            declared: self
                .stages
                .get(..above)
                .is_some_and(|stages| declares(stages, &lower)),
            name: lower,
            text: words.join(" "),
            shown: shown(name),
        });
    }
}

fn declares(stages: &[Stage], name: &str) -> bool {
    stages.iter().any(|s| s.name.as_deref() == Some(name))
}

/// `word`, unless it has a quote or an escape.
fn plain(word: &str) -> Option<&str> {
    (!word.contains(['"', '\'', '`', '\\'])).then_some(word)
}

/// Docker's rule for the name of a stage, without the two reserved names.
fn is_stage_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        && !["scratch", "context"]
            .iter()
            .any(|reserved| name.eq_ignore_ascii_case(reserved))
}

/// Whether the text after a `#` sets the escape character.
fn is_escape_directive(comment: &str) -> bool {
    comment
        .split_once('=')
        .is_some_and(|(key, _)| key.trim().eq_ignore_ascii_case("escape"))
}

/// The stages of a Dockerfile and their uses; `None` if any of it can't be
/// read with certainty.
fn parse(text: &str) -> Option<Dockerfile> {
    let mut file = Dockerfile::default();
    // The lines of an instruction that goes on.
    let mut open = String::new();
    for line in text.strip_prefix('\u{feff}').unwrap_or(text).lines() {
        // A heredoc or a conflict marker.
        if line.contains("<<") {
            return None;
        }
        let code = line.trim();
        if let Some(comment) = code.strip_prefix('#') {
            if is_escape_directive(comment) {
                return None;
            }
            continue;
        }
        // Docker skips blank lines and comments inside an instruction too.
        if code.is_empty() {
            continue;
        }
        if let Some(part) = line.trim_end().strip_suffix('\\') {
            if part.ends_with('\\') {
                return None;
            }
            // Joined as is: `--from=build\` and `er` make `builder`.
            open.push_str(part);
        } else if open.is_empty() {
            file.read(line)?;
        } else {
            open.push_str(line);
            file.read(&open)?;
            open.clear();
        }
    }
    file.read(&open)?;
    Some(file)
}
