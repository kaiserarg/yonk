//! A Dockerfile build stage or variable that one side renamed or removed, where
//! the other side added a use of it (beads yonk-1lp83.109 and yonk-1lp83.202).
//!
//! # Stages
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
//!
//! # Variables
//!
//! One side turns `ARG VER=1` into `ARG VERSION=1`, the other adds
//! `RUN curl x/$VER` to the same stage. Docker replaces a variable that nothing
//! sets with an empty string, and so does the shell of a `RUN`: the build may
//! even pass. Reported as a [`FindingKind::BrokenReference`] for a lost `ARG` or
//! `ENV` and a new `$VER` or `${VER}` in the same stage, in any instruction that
//! expands variables at build time.
//!
//! Base and the using side must set the variable in that stage, above every use
//! that side added. The other side must neither set nor use it there, and no
//! `ARG`, `ENV` or `ONBUILD` of the merge may name it in the stage or in a stage
//! it is built from. Doubt about variables never drops a finding about stages.
//!
//! Missed:
//! - all files the check for stages can't read, and files where a side added,
//!   removed, renamed or moved a stage;
//! - a stage whose image, or that of a stage it is built from, was changed, has
//!   a variable or is for Windows; files with a `SHELL` other than `sh`, `bash`,
//!   `ash` and `dash`;
//! - `FROM $VER` and an `ARG` above the first `FROM`;
//! - a use in a stage built from the one that lost the variable;
//! - a declaration that was only moved below the use, and `ENV VER=$VER`;
//! - names that Docker, a shell or a common image sets. `TARGETARCH` and the like
//!   do need their `ARG`, but are left out too;
//! - a variable whose first declaration in base, or a line above it, uses it
//!   (`ENV PATH=/x:$PATH`): the image gives it;
//! - `CMD`, `ENTRYPOINT`, `HEALTHCHECK` and `ONBUILD`, arguments in JSON form,
//!   and the `--flags` of an instruction;
//! - instructions with `${VER:-x}` or another modifier, or with quotes the
//!   scanner can't follow, and text in single quotes (`sh -c 'echo $VER'`);
//! - a `RUN` that names the variable without a `$` (`VER=2`, `read VER`), or has
//!   the word `.`, `source` or `eval`, or `export $..`: it may set the variable.
//!
//! A variable that an external image sets can't be seen, so its use would be
//! reported although it works.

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

/// The instructions in which Docker or the shell of the build expands `$NAME`.
const EXPANDED: [&str; 11] = [
    "ADD",
    "ARG",
    "COPY",
    "ENV",
    "EXPOSE",
    "LABEL",
    "RUN",
    "STOPSIGNAL",
    "USER",
    "VOLUME",
    "WORKDIR",
];

/// Variables that a shell or a common base image sets, next to the proxy and
/// platform ones and the prefixes in [`is_known`].
const KNOWN: [&str; 33] = [
    "PATH",
    "HOME",
    "USER",
    "PWD",
    "OLDPWD",
    "HOSTNAME",
    "SHELL",
    "TERM",
    "LANG",
    "UID",
    "EUID",
    "PPID",
    "IFS",
    "RANDOM",
    "SECONDS",
    "LINENO",
    "SHLVL",
    "TARGETSTAGE",
    "SOURCE_DATE_EPOCH",
    "GOPATH",
    "GOLANG_VERSION",
    "NODE_VERSION",
    "YARN_VERSION",
    "PYTHON_VERSION",
    "JAVA_HOME",
    "JAVA_VERSION",
    "RUBY_VERSION",
    "GEM_HOME",
    "CARGO_HOME",
    "RUSTUP_HOME",
    "RUST_VERSION",
    "NGINX_VERSION",
    "PGDATA",
];

/// A `FROM`, with its name in lower case.
struct Stage {
    name: Option<String>,
    image: String,
    /// What the `ARG` and `ENV` instructions of the stage set.
    vars: Vec<Var>,
}

/// A variable that an `ARG` or `ENV` sets.
struct Var {
    keyword: &'static str,
    name: String,
    /// As written; empty for an `ARG` without a default.
    value: String,
}

/// An instruction of a stage, for the check of variables.
struct Line {
    keyword: &'static str,
    /// All after the keyword, with single spaces.
    args: String,
}

/// A version of the file, with all the instructions of each stage.
struct Version<'a> {
    file: &'a Dockerfile,
    /// The `FROM` of each stage first.
    lines: Vec<Vec<Line>>,
}

impl<'a> Version<'a> {
    fn new(file: &'a Dockerfile, text: &str) -> Option<Self> {
        let lines = lines(text)?;
        Some(Version { file, lines })
    }
}

/// The stage (by number) and the name of each variable a side lost.
type LostVars<'a> = BTreeSet<(usize, &'a str)>;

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

/// Push a finding onto `out` for each stage or variable that one side renamed or
/// removed while the other side added a use of it.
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
    let vars = [
        lost_vars(&base, &ours, &theirs),
        lost_vars(&base, &theirs, &ours),
    ];
    if sides.iter().all(|(.., names)| names.is_empty()) && vars.iter().all(BTreeSet::is_empty) {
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
    // Doubt about the variables says nothing about the stages.
    let files = [&base, &ours, &theirs, &merged];
    found.extend(check_vars(f, files, vars).unwrap_or_default());
    Some(found)
}

/// The findings for the variables that each side (ours, theirs) lost. `files`
/// are base, ours, theirs and the merge.
fn check_vars(
    f: &FileVersions,
    files: [&Dockerfile; 4],
    lost: [LostVars; 2],
) -> Option<Vec<Finding>> {
    let [base, ours, theirs, merged] = files;
    let same_stages = |file: &Dockerfile| {
        let names = file.stages.iter().map(|s| &s.name);
        names.eq(base.stages.iter().map(|s| &s.name))
    };
    if lost.iter().all(BTreeSet::is_empty) || !files.into_iter().all(same_stages) {
        return None;
    }
    let base = Version::new(base, f.base)?;
    let ours = Version::new(ours, f.ours)?;
    let theirs = Version::new(theirs, f.theirs)?;
    let merged = Version::new(merged, f.merged)?;
    let mut shells = merged
        .lines
        .iter()
        .flatten()
        .filter(|l| l.keyword == "SHELL");
    if !shells.all(|l| is_posix_shell(&l.args)) {
        return None;
    }

    let [ours_lost, theirs_lost] = lost;
    let mut found = Vec::new();
    for (side, remover, adder, lost) in [
        (MergeSide::Ours, &ours, &theirs, ours_lost),
        (MergeSide::Theirs, &theirs, &ours, theirs_lost),
    ] {
        for (i, name) in lost {
            let Some((change, used)) = broken_var(name, i, [&base, remover, adder, &merged]) else {
                continue;
            };
            let finding = Finding {
                path: Some(f.path.to_string()),
                kind: FindingKind::BrokenReference,
                symbol: name.to_string(),
                side: Some(side),
                message: format!(
                    "{} {change}, but {} added `{used}`",
                    side.name(),
                    side.other().name(),
                ),
            };
            // Two stages can lose the same variable in the same way.
            if !found.contains(&finding) {
                found.push(finding);
            }
        }
    }
    Some(found)
}

/// What the remover did to the variable `name` of stage `i`, and the use that
/// the adder added, if the merge certainly breaks it. `versions` are base,
/// remover, adder and the merge.
fn broken_var(name: &str, i: usize, versions: [&Version; 4]) -> Option<(String, String)> {
    let [base, remover, adder, merged] = versions;
    let chain = merged.file.built_from(i);
    if is_known(name) || !chain.iter().all(|&stage| same_image(stage, versions)) {
        return None;
    }
    let base_lines = base.lines.get(i)?;
    // The image gives it, or the remover's own version was broken already.
    let mut others = base_lines
        .get(..=declaration(base_lines, name)?)?
        .iter()
        .chain(remover.lines.get(i)?);
    let mut in_scope = chain
        .iter()
        .filter_map(|&stage| merged.lines.get(stage))
        .flatten();
    if others.any(|l| refers(&l.args, name)) || in_scope.any(|l| may_set(l, name)) {
        return None;
    }

    let adder_lines = adder.lines.get(i)?;
    let (line, shown) = merged
        .lines
        .get(i)?
        .iter()
        .filter_map(|l| Some((l, use_of(l, name)?)))
        .find(|(l, _)| is_added_line(l, name, base_lines, adder_lines))?;
    let (base, remover) = (base.file.stages.get(i)?, remover.file.stages.get(i)?);
    let old = base.vars.iter().find(|v| v.name == name)?;
    let keyword = old.keyword;
    let change = match new_var(old, base, remover) {
        Some(new) => format!("renamed `{keyword} {name}` to `{keyword} {}`", new.name),
        None => format!("removed `{keyword} {name}`"),
    };
    let dots = if line.args == shown { "" } else { ".. " };
    Some((change, format!("{} {dots}{shown}", line.keyword)))
}

/// The variables that a stage of base and of `adder` sets, and the same stage of
/// `remover` doesn't.
fn lost_vars<'a>(base: &'a Dockerfile, remover: &Dockerfile, adder: &Dockerfile) -> LostVars<'a> {
    let stages = base.stages.iter().zip(&remover.stages).zip(&adder.stages);
    stages
        .enumerate()
        .flat_map(|(i, ((base, remover), adder))| {
            base.vars
                .iter()
                .map(|v| v.name.as_str())
                .filter(|name| adder.sets(name) && !remover.sets(name))
                .map(move |name| (i, name))
        })
        .collect()
}

/// Whether stage `i` has the same image in all `versions` (the merge last), and
/// one that is neither for Windows nor named by a variable.
fn same_image(i: usize, versions: [&Version; 4]) -> bool {
    let [base, .., merged] = versions;
    // With the flags: `--platform=windows/amd64`.
    let from = merged.lines.get(i).and_then(|lines| lines.first());
    let is_unix = from.is_some_and(|l| {
        let from = l.args.to_ascii_lowercase();
        !from.contains("windows") && !from.contains("nanoserver")
    });
    let image = base.file.stages.get(i).map(|s| &s.image);
    is_unix
        && image.is_some_and(|name| !name.contains('$'))
        && versions
            .iter()
            .all(|v| v.file.stages.get(i).map(|s| &s.image) == image)
}

/// Whether `adder` has more instructions like `line` in the stage than base, all
/// of them below the first one that sets `name`.
fn is_added_line(line: &Line, name: &str, base: &[Line], adder: &[Line]) -> bool {
    let like = |l: &Line| l.keyword == line.keyword && l.args == line.args;
    let count = |lines: &[Line]| lines.iter().filter(|l| like(l)).count();
    let is_below = |set: usize| adder.iter().position(like).is_some_and(|at| at > set);
    count(adder) > count(base) && declaration(adder, name).is_some_and(is_below)
}

/// Where the first instruction that sets `name` is in its stage.
fn declaration(stage: &[Line], name: &str) -> Option<usize> {
    stage
        .iter()
        .position(|l| declared(l.keyword, &l.args).iter().any(|v| v.name == name))
}

/// The variable of `remover` that `old` certainly became: the only new one, for
/// the only lost one, with that keyword and value.
fn new_var<'a>(old: &Var, base: &Stage, remover: &'a Stage) -> Option<&'a Var> {
    let like = |v: &&Var| v.keyword == old.keyword && v.value == old.value;
    let lost = base.vars.iter().filter(like);
    let new = remover.vars.iter().filter(like);
    let mut new = new.filter(|v| !base.sets(&v.name));
    let is_only = lost.filter(|v| !remover.sets(&v.name)).count() == 1;
    let first = new.next().filter(|_| is_only)?;
    new.next().is_none().then_some(first)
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

impl Stage {
    fn sets(&self, name: &str) -> bool {
        self.vars.iter().any(|v| v.name == name)
    }
}

impl Dockerfile {
    /// The number `i` and those of the stages that stage is built from.
    fn built_from(&self, i: usize) -> Vec<usize> {
        let mut chain = vec![i];
        let mut at = i;
        while let Some(above) = self.stages.get(at).and_then(|stage| {
            let is_it = |s: &Stage| {
                s.name
                    .as_deref()
                    .is_some_and(|n| n.eq_ignore_ascii_case(&stage.image))
            };
            self.stages.get(..at)?.iter().rposition(is_it)
        }) {
            chain.push(above);
            at = above;
        }
        chain
    }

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
        let (keyword, args) = split_keyword(instruction)?;
        let mut words = args.split_whitespace().peekable();
        if matches!(keyword, "ARG" | "ENV") {
            // An `ARG` above the first `FROM` is in no stage.
            if let Some(stage) = self.stages.last_mut() {
                stage.vars.extend(declared(keyword, args));
            }
            return Some(());
        }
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
                    vars: Vec::new(),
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

/// The keyword of an instruction and all after it. `None` if Docker doesn't know
/// the keyword.
fn split_keyword(instruction: &str) -> Option<(&'static str, &str)> {
    let code = instruction.trim();
    let (word, args) = code.split_once(char::is_whitespace).unwrap_or((code, ""));
    let keyword = INSTRUCTIONS
        .into_iter()
        .find(|k| k.eq_ignore_ascii_case(word))?;
    Some((keyword, args))
}

/// What an instruction sets, if it is an `ARG` or `ENV` with balanced quotes.
/// Leaves out what has no plain name.
fn declared(keyword: &'static str, args: &str) -> Vec<Var> {
    if !matches!(keyword, "ARG" | "ENV") {
        return Vec::new();
    }
    let Some(words) = quoted_words(args) else {
        return Vec::new();
    };
    let var = |name: &str, value: &str| {
        is_var_name(name).then(|| Var {
            keyword,
            name: name.to_string(),
            value: value.to_string(),
        })
    };
    match words.first() {
        // The old form, `ENV NAME some value`.
        Some(name) if keyword == "ENV" && !name.contains('=') => {
            let value = args.trim().strip_prefix(name).unwrap_or_default();
            var(name, value.trim()).into_iter().collect()
        }
        _ => words
            .iter()
            .filter_map(|word| {
                let (name, value) = word.split_once('=').unwrap_or((word, ""));
                var(name, value)
            })
            .collect(),
    }
}

/// Split at the spaces outside quotes. `None` if a quote isn't closed.
fn quoted_words(text: &str) -> Option<Vec<&str>> {
    let mut words = Vec::new();
    let mut start = None;
    let mut quote = None;
    let mut chars = text.char_indices();
    while let Some((i, c)) = chars.next() {
        if quote.is_none() && c.is_whitespace() {
            if let Some(from) = start.take() {
                words.push(text.get(from..i)?);
            }
            continue;
        }
        start = start.or(Some(i));
        match c {
            '\\' if quote != Some('\'') => {
                chars.next();
            }
            '"' | '\'' if quote.is_none() => quote = Some(c),
            _ if quote == Some(c) => quote = None,
            _ => {}
        }
    }
    if let Some(from) = start {
        words.push(text.get(from..)?);
    }
    quote.is_none().then_some(words)
}

fn is_var_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Whether something other than the Dockerfile's own `ARG` and `ENV` may well
/// set `name`.
fn is_known(name: &str) -> bool {
    let is_proxy = name
        .strip_suffix("_PROXY")
        .is_some_and(|kind| ["HTTP", "HTTPS", "FTP", "NO", "ALL"].contains(&kind))
        || name
            .strip_suffix("_proxy")
            .is_some_and(|kind| ["http", "https", "ftp", "no", "all"].contains(&kind));
    let platform = name
        .strip_prefix("TARGET")
        .or_else(|| name.strip_prefix("BUILD"));
    is_proxy
        || platform.is_some_and(|p| ["PLATFORM", "OS", "ARCH", "VARIANT"].contains(&p))
        || ["BUILDKIT_", "LC_", "BASH", "PHP_"]
            .iter()
            .any(|prefix| name.starts_with(prefix))
        || KNOWN.contains(&name)
}

/// Whether the arguments of a `SHELL` name a shell that expands `$NAME` as `sh`
/// does.
fn is_posix_shell(args: &str) -> bool {
    let program = args
        .strip_prefix('[')
        .and_then(|list| list.trim_start().strip_prefix('"'))
        .and_then(|rest| rest.split_once('"'))
        .and_then(|(program, _)| program.rsplit('/').next());
    program.is_some_and(|p| ["sh", "bash", "ash", "dash"].contains(&p))
}

/// Docker's scanner takes any letter into a name, a shell only the ASCII ones.
fn is_name_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The text before and after each place that has `name` as a whole word.
fn mentions<'a>(text: &'a str, name: &'a str) -> impl Iterator<Item = (&'a str, &'a str)> {
    text.match_indices(name).filter_map(|(i, found)| {
        let (before, after) = (text.get(..i)?, text.get(i + found.len()..)?);
        (!before.ends_with(is_name_char) && !after.starts_with(is_name_char))
            .then_some((before, after))
    })
}

/// Whether `text` has `$name` or `${name`, even in quotes.
fn refers(text: &str, name: &str) -> bool {
    mentions(text, name).any(|(before, _)| before.ends_with('$') || before.ends_with("${"))
}

/// Whether `text` has `name` other than as `$name` or `${name`.
fn names(text: &str, name: &str) -> bool {
    mentions(text, name).any(|(before, _)| !before.ends_with('$') && !before.ends_with("${"))
}

/// Whether an instruction may set `name` for the ones below it.
fn may_set(line: &Line, name: &str) -> bool {
    matches!(line.keyword, "ARG" | "ENV" | "ONBUILD") && names(&line.args, name)
}

/// Whether the command of a `RUN` may set `name` for itself.
fn may_set_itself(command: &str, name: &str) -> bool {
    let mut words = command.split(|c: char| c.is_whitespace() || "\"'`;&|(){}".contains(c));
    // `export $(cat .env)`
    let mut exported = mentions(command, "export").map(|(_, after)| after);
    names(command, name)
        || words.any(|word| matches!(word, "." | "source" | "eval"))
        || exported.any(|after| after.trim_start_matches([' ', '"']).starts_with(['$', '`']))
}

/// `$name` or `${name}` as the instruction has it, if it is certainly expanded
/// and the instruction neither sets the variable nor has a default for it.
fn use_of<'a>(line: &'a Line, name: &str) -> Option<&'a str> {
    let is_run = line.keyword == "RUN";
    if !EXPANDED.contains(&line.keyword)
        || !refers(&line.args, name)
        || (is_run && may_set_itself(&line.args, name))
    {
        return None;
    }
    let mut text = line.args.as_str();
    while text.starts_with("--") {
        let (flag, rest) = text.split_once(' ')?;
        plain(flag)?;
        text = rest;
    }
    let mut modified = mentions(text, name)
        .filter(|(before, after)| before.ends_with("${") && !after.starts_with('}'));
    if text.starts_with('[') || modified.next().is_some() {
        return None;
    }

    let has_single = text.contains('\'');
    let mut found = None;
    let mut quote = None;
    let mut word_starts = true;
    let mut chars = text.char_indices();
    while let Some((i, c)) = chars.next() {
        let at_start = std::mem::replace(&mut word_starts, false);
        match (quote, c) {
            (Some('\''), _) => {
                if c == '\'' {
                    quote = None;
                }
            }
            (_, '\\') => {
                chars.next();
            }
            (Some(_), '"') => quote = None,
            (None, '"' | '\'') => quote = Some(c),
            // Quotes start afresh in a command in double quotes.
            (Some(_), '`') if has_single => return None,
            (_, '$') => {
                let rest = text.get(i + 1..)?;
                if rest.starts_with('\'')
                    || (rest.starts_with('(') && quote.is_some() && has_single)
                {
                    return None;
                }
                if rest.starts_with('$') {
                    chars.next();
                } else {
                    found = found.or_else(|| variable_at(text.get(i..)?, name));
                }
            }
            // The rest is a comment of the shell.
            (None, '#') if is_run && at_start => return found,
            (None, _) => word_starts = c.is_whitespace() || ";&|()".contains(c),
            _ => {}
        }
    }
    if quote.is_some() {
        return None;
    }
    found
}

/// `$name` or `${name}` at the start of `text`.
fn variable_at<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let rest = text.strip_prefix('$')?;
    let after = match rest.strip_prefix('{') {
        Some(braced) => braced.strip_prefix(name)?.strip_prefix('}')?,
        None => rest
            .strip_prefix(name)
            .filter(|after| !after.starts_with(is_name_char))?,
    };
    text.strip_suffix(after)
}

/// The stages of a Dockerfile and their uses; `None` if any of it can't be
/// read with certainty.
fn parse(text: &str) -> Option<Dockerfile> {
    let mut file = Dockerfile::default();
    each_instruction(text, |instruction| file.read(instruction))?;
    Some(file)
}

/// The instructions of each stage, its `FROM` first.
fn lines(text: &str) -> Option<Vec<Vec<Line>>> {
    let mut stages: Vec<Vec<Line>> = Vec::new();
    each_instruction(text, |instruction| {
        let (keyword, args) = split_keyword(instruction)?;
        if keyword == "FROM" {
            stages.push(Vec::new());
        }
        if let Some(stage) = stages.last_mut() {
            let words: Vec<&str> = args.split_whitespace().collect();
            stage.push(Line {
                keyword,
                args: words.join(" "),
            });
        }
        Some(())
    })?;
    Some(stages)
}

/// Call `read` with each instruction, its continuation lines joined. `None` if
/// `read` returns it, or the text can't be split with certainty.
fn each_instruction(text: &str, mut read: impl FnMut(&str) -> Option<()>) -> Option<()> {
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
            read(line)?;
        } else {
            open.push_str(line);
            read(&open)?;
            open.clear();
        }
    }
    if open.trim().is_empty() {
        return Some(());
    }
    read(&open)
}
