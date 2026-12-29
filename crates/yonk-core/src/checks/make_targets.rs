//! A Makefile target that one side renamed or removed, where the other side
//! added a use of it (beads yonk-1lp83.110, yonk-1lp83.207 and yonk-1lp83.386).
//!
//! One side renames the rule `gen` to `generate`, the other adds `all: gen`.
//! The two edits don't touch, so the merge is clean, but `make all` stops with
//! "No rule to make target 'gen', needed by 'all'". Each lost name is one
//! [`FindingKind::BrokenReference`], at the first rule of the merged file with
//! a prerequisite the other side added. The files are `Makefile`,
//! `GNUmakefile` and `*.mk`.
//!
//! The use may also be a recipe line that runs the same Makefile again: one
//! side renames `build`, the other adds `deploy:` with the line
//! `$(MAKE) build`. The line counts if it is exactly `$(MAKE)` or `${MAKE}` and
//! plain target names, and nothing that runs before it names a path with
//! `build` in it, which it may create. A name that is also a new prerequisite
//! is reported once, as that.
//!
//! The use may also be a workflow step: one side renames `build` in the
//! Makefile at the root, the other adds `run: make build` to a file in
//! `.github/workflows/`. That is one finding per name and workflow, in the
//! workflow. The step counts if `make` has only plain target names and
//! certainly runs at the root, on this commit's Makefile (see [`make_uses`]).
//! If the removing side's own version of a workflow in the merge still has
//! `make` and the name on a line, nothing is reported.
//!
//! A line scanner reads the versions of a Makefile, and only when both sides
//! changed it, or one did and a changed workflow has the word `make`. `merged`
//! is read only when a side lost a target the other kept, a workflow only when
//! its adding side has more lines with `make` and that name, and the
//! repository is asked only when there is something to report.
//!
//! # What is missed
//!
//! Whatever can't be told with certainty gives no finding:
//!
//! - Without a [`RepoFiles`] that can list directories nothing is reported, as
//!   `gen` may be a file. A file such as `gen.c` counts too: make's built-in
//!   rules may build `gen` from it.
//! - A file with an `include`, `define`, `eval`, `vpath`, `.DEFAULT`, a
//!   variable in a target or in `.PHONY`, or any line the scanner doesn't know
//!   (conflict markers, BSD make) is skipped.
//! - A use counts only in a rule outside conditionals whose prerequisites are
//!   all plain names. A target defined in a conditional is never called lost.
//! - A name that a pattern or suffix rule may make, that is still in `.PHONY`,
//!   or that the removing side still uses or has in a variable. A target like
//!   `.env` reads as a suffix rule, which may make any name.
//! - Uses in another file than the lost rule, except workflows, and a
//!   `Makefile` beside a `GNUmakefile` or `makefile`, which make reads instead.
//! - A file that another Makefile includes, unless that one includes nothing
//!   else, and can't make the name and doesn't mention it either. A `*.mk` file
//!   that no Makefile includes is skipped; a `Makefile` is not.
//! - Any file, if it can't be told who includes it: a Makefile anywhere in the
//!   repository, or a file it includes, has a variable or a glob in an
//!   `include`, or includes a file that can't be read (a generated one, say).
//!
//! And for `$(MAKE)` in a recipe:
//!
//! - A line with an option (`-C`, `-f`), a variable, a `cd`, a comment or any
//!   other shell syntax, with a prefix (`-`, `@`, `+`), or continued with a
//!   backslash. `target: ; $(MAKE) build`, and a line in a conditional.
//! - A file, or one that includes it, that mentions `MAKE`, `MAKEFLAGS` or the
//!   like outside recipes, or has `.ONESHELL` or `.IGNORE`.
//! - A target with more than one recipe, or that an including file has too.
//! - A name in a path in a variable, or in an earlier command: of the recipe,
//!   of a prerequisite, or of a target that an earlier `$(MAKE)` makes. For an
//!   including file, in any of its recipes. The same if such an earlier command
//!   may write a Makefile (`git checkout`, `configure`).
//! - A name that the removing side still has on a recipe line with `make`.
//! - The targets of another Makefile.
//!
//! And for workflow steps:
//!
//! - `make` with an option or a `NAME=value`, `$(MAKE)`, `gmake`, and `make`
//!   behind another word (`sudo make build`).
//! - The rest of a `run` from the first line with a quote, `;`, `|`, `$` or
//!   other special character, a `cd`, or control flow. A folded (`>`) `run`.
//! - A step, job or workflow with a `working-directory` or another shell than
//!   `bash` and `sh`, or that may fail; a job that checks out something else
//!   or may write a Makefile; a reusable or templated workflow, and one that
//!   sets `MAKEFLAGS`.
//! - A name that an earlier command or `with:` value of the job has too, as it
//!   may create that file.
//! - A Makefile outside the root, a deleted one, and `makefile`.
//! - Workflows the merge didn't change: they are not read, so it isn't noticed
//!   either that one of them was broken before the merge.
//!
//! Known limits: a directory with only subdirectories looks absent, because
//! [`RepoFiles::files_in`] lists files. An earlier step may create a file with
//! the target's name without naming it (`make z build`, where `z` writes
//! `build`), and so may an earlier command of a recipe. `$(MAKE) build` runs
//! another Makefile if this one was started from elsewhere
//! (`make -f sub/Makefile`).

use super::{
    is_yaml_block_header, yaml_quoted, yaml_split_key, yaml_uncommented, FileVersions, Finding,
    FindingKind, MergeSide, RepoFiles, BASE, MAX_FILE_BYTES, MERGED,
};
use crate::structured::{yaml, Structured};
use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::HashSet;

/// The names make looks for, in its order.
const MAIN: [&str; 3] = ["GNUmakefile", "makefile", "Makefile"];

/// Targets with a meaning of their own, which are no suffix rules.
const SPECIAL: [&str; 16] = [
    ".PHONY",
    ".SUFFIXES",
    ".PRECIOUS",
    ".INTERMEDIATE",
    ".NOTINTERMEDIATE",
    ".SECONDARY",
    ".SECONDEXPANSION",
    ".DELETE_ON_ERROR",
    ".IGNORE",
    ".LOW_RESOLUTION_TIME",
    ".SILENT",
    ".EXPORT_ALL_VARIABLES",
    ".NOTPARALLEL",
    ".ONESHELL",
    ".POSIX",
    ".WAIT",
];

/// Commands after which another Makefile than this commit's may be there.
const REPLACES_FILES: [&str; 8] = [
    "git checkout",
    "git switch",
    "git clone",
    "gh pr checkout",
    "cmake",
    "configure",
    "Makefile",
    "makefile",
];

/// A recipe line that certainly makes `names` with the same Makefile.
struct Submake {
    /// The line in the file, from 1.
    line: usize,
    /// Its index in the recipe.
    at: usize,
    names: Vec<String>,
}

struct Rule {
    /// The first line, from 1.
    line: usize,
    targets: Vec<String>,
    /// The prerequisites or, unless `certain`, every word that may be one.
    needs: Vec<String>,
    /// Whether this certainly is a rule for its targets, whatever it needs.
    defines: bool,
    /// Whether each target also certainly needs each of `needs`.
    certain: bool,
    recipe: Vec<String>,
    submakes: Vec<Submake>,
}

impl Rule {
    /// The first recipe line that certainly makes `name`.
    fn submake(&self, name: &str) -> Option<&Submake> {
        self.submakes.iter().find(|s| has(&s.names, name))
    }

    /// Whether a recipe line may make `name`, in whatever way.
    fn may_run(&self, name: &str) -> bool {
        let mut lines = self.recipe.iter();
        lines.any(|l| runs_make(l) && has_word(l, name))
    }
}

#[derive(Default)]
struct Makefile {
    rules: Vec<Rule>,
    /// The values of the variables.
    values: Vec<String>,
    /// The files it includes.
    includes: Vec<String>,
    /// Whether a line outside the recipes may change what `$(MAKE)` does.
    alters_make: bool,
}

impl Makefile {
    fn targets(&self) -> HashSet<&str> {
        let targets = self.rules.iter().flat_map(|r| &r.targets);
        targets.map(String::as_str).collect()
    }

    fn has_target(&self, name: &str) -> bool {
        self.rules.iter().any(|r| has(&r.targets, name))
    }

    /// Whether `name` is a prerequisite, or may be one through a variable.
    fn mentions(&self, name: &str) -> bool {
        self.rules.iter().any(|r| has(&r.needs, name))
            || self.values.iter().any(|v| has_word(v, name))
    }

    /// Whether a recipe line `$(MAKE) name` may do something else than make
    /// `name` in this directory and stop if that fails.
    fn unclear_submake(&self) -> bool {
        // With `.ONESHELL` a `cd` on an earlier line still holds.
        self.alters_make || self.has_target(".ONESHELL") || self.has_target(".IGNORE")
    }

    /// Whether a variable has a path with `name` in it.
    fn has_path_value(&self, name: &str) -> bool {
        self.values.iter().any(|v| has_path(v, name))
    }

    /// Whether this file, which includes the one with `$(MAKE) name` in the
    /// recipe of `user`, may be why that works.
    fn may_help_submake(&self, user: &str, name: &str) -> bool {
        self.unclear_submake()
            || self.has_target(user)
            || self.has_path_value(name)
            || self.rules.iter().any(|r| {
                let mut texts = r.targets.iter().chain(&r.recipe);
                texts.any(|t| has_path(t, name))
            })
    }

    /// Whether make may accept or build `name` because of this file.
    fn may_make(&self, name: &str) -> bool {
        let sources = sources(name);
        self.may_build(name)
            || copied_from(name).is_some_and(|n| self.may_build(n))
            || self.rules.iter().any(|r| {
                let special = r.targets.iter().any(|t| t.starts_with('.'));
                let mut words = r.targets.iter().chain(&r.needs);
                (special && has(&r.needs, name))
                    || words.any(|w| w != name && sources.iter().any(|s| w.starts_with(s.as_str())))
            })
    }

    /// Whether a rule of this file is, or may be, for `name`.
    fn may_build(&self, name: &str) -> bool {
        let last = split_path(name).1;
        let mut targets = self.rules.iter().flat_map(|r| &r.targets);
        targets.any(|t| t == name || matches_pattern(t, name, last) || matches_suffix(t, name))
    }
}

/// Push a finding onto `out` for each target that one side removed from a
/// Makefile while the other side added a rule that needs it, or a recipe line
/// or workflow step that makes it.
pub(super) fn run(files: &[FileVersions], repo: Option<&dyn RepoFiles>, out: &mut Vec<Finding>) {
    let Some(repo) = repo else { return };
    check_rules(files, repo, out);
    // `None`: nothing to look at, or a file can't be read with certainty.
    out.extend(check_workflows(files, repo).unwrap_or_default());
}

fn check_rules(files: &[FileVersions], repo: &dyn RepoFiles, out: &mut Vec<Finding>) {
    for f in files {
        if !is_makefile(f.path) || !both_changed(f) {
            continue;
        }
        // `None`: something in the file can't be read with certainty.
        let mut found = check_file(f).unwrap_or_default();
        if found.is_empty() || is_shadowed(f.path, files, repo) {
            continue;
        }
        let dir = split_path(f.path).0;
        found.retain(|(x, _)| !may_exist(dir, &x.symbol, files, repo));
        if found.is_empty() {
            continue;
        }
        let Some(includers) = includers(f.path, files, repo) else {
            continue;
        };
        // Nobody runs a `*.mk` file that nothing includes.
        if includers.is_empty() && !MAIN.contains(&split_path(f.path).1) {
            continue;
        }
        found.retain(|(x, submake_of)| {
            let name = x.symbol.as_str();
            includers.iter().all(|(at, makefile)| {
                !makefile.mentions(name)
                    && !makefile.may_make(name)
                    && !submake_of
                        .as_ref()
                        .is_some_and(|user| makefile.may_help_submake(user, name))
                    && (*at == dir || !may_exist(at, name, files, repo))
            })
        });
        out.extend(found.into_iter().map(|(x, _)| x));
    }
}

fn is_makefile(path: &str) -> bool {
    let name = split_path(path).1;
    matches!(name, "Makefile" | "GNUmakefile") || name.ends_with(".mk")
}

/// The directory of `path`, with its slash, and the file name.
fn split_path(path: &str) -> (&str, &str) {
    let name = path.rsplit('/').next().unwrap_or(path);
    (path.strip_suffix(name).unwrap_or(""), name)
}

/// Whether every version is there and small enough to read.
fn is_complete(f: &FileVersions) -> bool {
    [f.base, f.ours, f.theirs, f.merged]
        .iter()
        .all(|t| !t.is_empty() && t.len() <= MAX_FILE_BYTES)
}

fn both_changed(f: &FileVersions) -> bool {
    is_complete(f) && f.ours != f.base && f.theirs != f.base && f.ours != f.theirs
}

/// Read a Makefile that includes nothing.
fn read(text: &str) -> Option<Makefile> {
    scan(text).filter(|m| m.includes.is_empty())
}

/// The targets of base that exactly one side lost, with that side and the rule
/// in base.
fn lost_targets<'m>(
    base: &'m Makefile,
    ours: &Makefile,
    theirs: &Makefile,
) -> Vec<(MergeSide, &'m Rule, &'m str)> {
    let mut lost = Vec::new();
    for (side, removing, adding) in [
        (MergeSide::Ours, ours, theirs),
        (MergeSide::Theirs, theirs, ours),
    ] {
        let (removing, adding) = (removing.targets(), adding.targets());
        let mut seen = HashSet::new();
        for rule in base.rules.iter().filter(|r| r.defines) {
            for name in rule.targets.iter().map(String::as_str) {
                if is_plain(name)
                    && !removing.contains(name)
                    && adding.contains(name)
                    && seen.insert(name)
                {
                    lost.push((side, rule, name));
                }
            }
        }
    }
    lost
}

/// The findings of one file, before anything outside it is looked at. Each has
/// the target with the recipe, if the use is a `$(MAKE)` in one.
fn check_file(f: &FileVersions) -> Option<Vec<(Finding, Option<String>)>> {
    let versions = [read(f.base)?, read(f.ours)?, read(f.theirs)?];
    let base = versions.get(BASE)?;
    let [_, ours, theirs] = &versions;
    let mut lost = lost_targets(base, ours, theirs);
    if lost.is_empty() {
        return None;
    }

    let merged = read(f.merged)?;
    let certain = merged.rules.iter().filter(|r| r.certain);
    let needed: HashSet<&str> = certain
        .flat_map(|r| {
            r.needs
                .iter()
                .chain(r.submakes.iter().flat_map(|s| &s.names))
        })
        .map(String::as_str)
        .collect();
    lost.retain(|(_, _, name)| needed.contains(name));
    let mut found = Vec::new();
    for (side, rule, name) in lost {
        let removing = versions.get(side.version())?;
        let adding = versions.get(side.other().version())?;
        // Still used by the side that removed it: that side was broken already.
        if removing.mentions(name) || merged.may_make(name) {
            continue;
        }
        let (remover, adder) = (side.name(), side.other().name());
        let (added, submake_of) = if let Some((user, line)) = added_use(name, base, adding, &merged)
        {
            let added = format!("added it as a prerequisite of `{user}` (line {line})");
            (added, None)
        } else if let Some((user, line)) = added_submake(name, base, removing, adding, &merged) {
            let added = format!("added `$(MAKE) {name}` to the recipe of `{user}` (line {line})");
            (added, Some(user.to_string()))
        } else {
            continue;
        };
        let change = match new_name(rule, base, removing, &merged) {
            Some(new) => format!("{remover} renamed the target `{name}` to `{new}`"),
            None => format!("{remover} removed the target `{name}`"),
        };
        let finding = Finding {
            path: Some(f.path.to_string()),
            kind: FindingKind::BrokenReference,
            symbol: name.to_string(),
            side: Some(side),
            message: format!("{change}, but {adder} {added}"),
        };
        found.push((finding, submake_of));
    }
    Some(found)
}

/// The first merged target that needs `name` because the adding side said so,
/// and the line of its rule.
fn added_use<'m>(
    name: &str,
    base: &Makefile,
    adding: &Makefile,
    merged: &'m Makefile,
) -> Option<(&'m str, usize)> {
    let needs = |m: &Makefile, target: &str, certain: bool| {
        m.rules
            .iter()
            .any(|r| (r.certain || !certain) && has(&r.targets, target) && has(&r.needs, name))
    };
    let uses = merged.rules.iter();
    uses.filter(|r| r.certain && has(&r.needs, name))
        .flat_map(|r| r.targets.iter().map(|t| (t.as_str(), r.line)))
        .find(|(t, _)| needs(adding, t, true) && !needs(base, t, false))
}

/// The first merged target whose recipe certainly fails at a `$(MAKE) name`
/// that the adding side added, and the line of that.
fn added_submake<'m>(
    name: &str,
    base: &Makefile,
    removing: &Makefile,
    adding: &Makefile,
    merged: &'m Makefile,
) -> Option<(&'m str, usize)> {
    // Still run by the side that removed it: that side was broken already.
    if merged.unclear_submake()
        || merged.has_path_value(name)
        || removing.rules.iter().any(|r| r.may_run(name))
    {
        return None;
    }
    let any = |m: &Makefile, target: &str, test: &dyn Fn(&Rule) -> bool| {
        let mut rules = m.rules.iter();
        rules.any(|r| has(&r.targets, target) && test(r))
    };
    let is_added = |target: &str| {
        any(adding, target, &|r| r.certain && r.submake(name).is_some())
            && !any(base, target, &|r| r.may_run(name))
    };
    // Make runs only the last of several recipes.
    let has_one_recipe = |target: &str| {
        let rules = merged.rules.iter();
        rules
            .filter(|r| !r.recipe.is_empty() && has(&r.targets, target))
            .count()
            == 1
    };
    let uses = merged.rules.iter().filter(|r| r.certain);
    uses.filter_map(|r| Some((r, r.submake(name)?)))
        .flat_map(|(r, s)| r.targets.iter().map(move |t| (r, s, t.as_str())))
        .find(|(r, s, t)| {
            is_added(t) && has_one_recipe(t) && !may_create_before(merged, r, s, t, name)
        })
        .map(|(_, s, t)| (t, s.line))
}

/// Whether something that runs before the line `submake` in the recipe that
/// `rule` has for `target` may create the file `name`, or another Makefile.
fn may_create_before(
    merged: &Makefile,
    rule: &Rule,
    submake: &Submake,
    target: &str,
    name: &str,
) -> bool {
    let is_suspicious = |line: &String| {
        made_by_submake(line).is_none()
            && (has_path(line, name) || REPLACES_FILES.iter().any(|c| line.contains(c)))
    };
    let earlier = rule.recipe.get(..submake.at).unwrap_or_default();
    if earlier.iter().any(is_suspicious) {
        return true;
    }
    // The targets that may be made before.
    let own = merged.rules.iter().filter(|r| has(&r.targets, target));
    let mut open: Vec<&str> = own.flat_map(|r| &r.needs).map(String::as_str).collect();
    open.extend(made_names(earlier));
    let same_line = submake.names.iter().map(String::as_str);
    open.extend(same_line.take_while(|n| *n != name));
    let mut seen = HashSet::new();
    while let Some(made) = open.pop() {
        if !seen.insert(made) {
            continue;
        }
        if has_path(made, name) {
            return true;
        }
        let last = split_path(made).1;
        for rule in merged.rules.iter().filter(|r| {
            let mut targets = r.targets.iter();
            targets.any(|t| t == made || matches_pattern(t, made, last) || matches_suffix(t, made))
        }) {
            if rule.recipe.iter().any(is_suspicious) {
                return true;
            }
            open.extend(rule.needs.iter().map(String::as_str));
            open.extend(made_names(&rule.recipe));
        }
    }
    false
}

/// Every word of the recipe lines with a `make`: the names it may make.
fn made_names(recipe: &[String]) -> impl Iterator<Item = &str> {
    recipe
        .iter()
        .filter(|l| runs_make(l))
        .flat_map(|l| pieces(l))
}

fn runs_make(line: &str) -> bool {
    line.contains("make") || line.contains("MAKE")
}

/// The one new target of the removing side with the recipe of the lost `rule`.
fn new_name<'r>(
    rule: &Rule,
    base: &Makefile,
    removing: &'r Makefile,
    merged: &Makefile,
) -> Option<&'r str> {
    if rule.recipe.is_empty() {
        return None;
    }
    let same = removing.rules.iter().filter(|r| r.recipe == rule.recipe);
    let mut new = same
        .flat_map(|r| &r.targets)
        .filter(|t| !base.has_target(t) && merged.has_target(t));
    let name = new.next()?;
    new.next().is_none().then_some(name)
}

/// The findings in workflows, for the Makefile at the root.
fn check_workflows(files: &[FileVersions], repo: &dyn RepoFiles) -> Option<Vec<Finding>> {
    let changed = |f: &FileVersions| f.ours != f.base || f.theirs != f.base;
    let makefile = files.iter().find(|f| {
        matches!(f.path, "Makefile" | "GNUmakefile")
            && changed(f)
            && is_complete(f)
            // Make reads this one, not the `Makefile` beside it.
            && (f.path != "Makefile" || !files.iter().any(|o| o.path == "GNUmakefile"))
    })?;
    let workflows: Vec<Workflow> = files
        .iter()
        .filter(|f| is_workflow(f.path))
        .map(Workflow::new)
        .collect();
    if !workflows
        .iter()
        .any(|w| changed(w.file) && w.file.merged.contains("make"))
    {
        return None;
    }

    let versions = [
        read(makefile.base)?,
        read(makefile.ours)?,
        read(makefile.theirs)?,
    ];
    let base = versions.get(BASE)?;
    let [_, ours, theirs] = &versions;
    let lost = lost_targets(base, ours, theirs);
    if lost.is_empty() || !workflows.iter().all(Workflow::is_small) {
        return None;
    }
    let merged = read(makefile.merged)?;

    let mut found = Vec::new();
    for (side, rule, name) in lost {
        let removing = versions.get(side.version())?;
        // Still used by the side that removed it: that side was broken already.
        if merged.may_make(name) || removing.mentions(name) {
            continue;
        }
        let uses = added_steps(&workflows, name, side.other());
        if uses.is_empty()
            || is_shadowed(makefile.path, files, repo)
            || may_exist("", name, files, repo)
        {
            continue;
        }
        let (remover, adder) = (side.name(), side.other().name());
        let path = makefile.path;
        let change = match new_name(rule, base, removing, &merged) {
            Some(new) => format!("{remover} renamed the target `{name}` to `{new}` in {path}"),
            None => format!("{remover} removed the target `{name}` from {path}"),
        };
        found.extend(uses.into_iter().map(|(workflow, step)| Finding {
            path: Some(workflow.to_string()),
            kind: FindingKind::BrokenReference,
            symbol: name.to_string(),
            side: Some(side),
            message: format!(
                "{change}, but {adder} added `make {name}` to the job `{}` (line {})",
                step.job, step.line
            ),
        }));
    }
    Some(found)
}

/// The workflows in which only the side `adder` added a `make name`, each with
/// its first such step in the merge.
fn added_steps<'w>(
    workflows: &'w [Workflow],
    name: &str,
    adder: MergeSide,
) -> Vec<(&'w str, &'w Use)> {
    let count = |v: usize| -> usize { workflows.iter().map(|w| w.mentions(name, v)).sum() };
    // A step that moved to another workflow is not new.
    if count(adder.other().version()) > 0 || count(adder.version()) <= count(BASE) {
        return Vec::new();
    }
    let added = |w: &'w Workflow| {
        if w.mentions(name, adder.version()) <= w.mentions(name, BASE) {
            return None;
        }
        let adding = w.uses(adder.version())?;
        let step = w.uses(MERGED)?.iter().find(|u| {
            let same = |a: &&Use| a.name == name && a.job == u.job;
            u.name == name && adding.iter().any(|a| same(&a))
        })?;
        // Last, as it parses each version.
        w.is_readable().then_some((w.file.path, step))
    };
    workflows.iter().filter_map(added).collect()
}

/// Whether a lost target of this name can be reported at all.
fn is_plain(name: &str) -> bool {
    !name.is_empty() && !name.starts_with(['.', '/', '-']) && !name.contains("..")
}

fn has(words: &[String], name: &str) -> bool {
    words.iter().any(|w| w == name)
}

fn has_word(text: &str, word: &str) -> bool {
    pieces(text).any(|w| w == word)
}

/// The runs of name characters in `text`.
fn pieces(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c| !is_name_char(c))
        .map(normal)
        .filter(|w| !w.is_empty())
}

fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/' | '+' | '@')
}

/// `name` without a leading `./`, as make reads it.
fn normal(mut name: &str) -> &str {
    while let Some(rest) = name.strip_prefix("./").filter(|r| !r.is_empty()) {
        name = rest.trim_start_matches('/');
    }
    name
}

/// What the names of the files start with that a built-in rule may make `name`
/// from: `gen.c` for `gen`, `foo.c` for `foo.o`.
fn sources(name: &str) -> Vec<String> {
    let mut found = vec![format!("{name}."), format!("{name},")];
    let (dir, last) = split_path(name);
    if let Some((stem, _)) = last.rsplit_once('.').filter(|(s, _)| !s.is_empty()) {
        found.push(format!("{dir}{stem}."));
    }
    found
}

/// The file that the built-in rule `%.out: %` copies to `name`.
fn copied_from(name: &str) -> Option<&str> {
    let from = name.strip_suffix(".out")?;
    (!from.is_empty() && !from.ends_with('/')).then_some(from)
}

/// Whether the pattern rule `target` matches `name`, or its last part.
fn matches_pattern(target: &str, name: &str, last: &str) -> bool {
    let Some((start, end)) = target.split_once('%') else {
        return false;
    };
    [name, last]
        .iter()
        .any(|n| n.strip_prefix(start).is_some_and(|n| n.ends_with(end)))
}

/// Whether `target` may be a suffix rule (`.c.o`, `.sh`) that makes `name`.
fn matches_suffix(target: &str, name: &str) -> bool {
    let Some(rest) = target.strip_prefix('.') else {
        return false;
    };
    if SPECIAL.contains(&target) || target.contains(['/', '%']) {
        return false;
    }
    !rest.contains('.')
        || rest
            .match_indices('.')
            .any(|(i, _)| rest.get(i..).is_some_and(|end| name.ends_with(end)))
}

/// Whether make reads another file of the directory instead of this one.
fn is_shadowed(path: &str, files: &[FileVersions], repo: &dyn RepoFiles) -> bool {
    let (dir, name) = split_path(path);
    if name != "Makefile" {
        return false;
    }
    let other = |p: &str| {
        let (d, n) = split_path(p);
        d == dir && n != name && MAIN.contains(&n)
    };
    files.iter().any(|f| other(f.path))
        || repo
            .files_in(dir.trim_end_matches('/'))
            .map_or(true, |listed| listed.iter().any(|p| other(p)))
}

/// Whether `name`, seen from `dir`, may be a file or directory, or something
/// that a built-in rule makes from a file. Also `true` if that can't be told.
fn may_exist(dir: &str, name: &str, files: &[FileVersions], repo: &dyn RepoFiles) -> bool {
    let path = format!("{dir}{name}");
    let sources = sources(&path);
    let taken = |p: &str| {
        p.strip_prefix(path.as_str())
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
            || sources.iter().any(|s| p.starts_with(s.as_str()))
    };
    // Whatever its text: an empty one may be an empty file.
    if files.iter().any(|f| taken(f.path)) {
        return true;
    }
    let (parent, last) = split_path(&path);
    repo.files_in(parent.trim_end_matches('/'))
        .map_or(true, |listed| listed.iter().any(|p| taken(p)))
        || repo.files_in(&path).map_or(true, |below| !below.is_empty())
        // Unlike `files_in`, this has the files the merge left in conflict.
        || repo
            .files_named(&[last.to_string()])
            .map_or(true, |named| named.contains(&path))
        || copied_from(name).is_some_and(|n| may_exist(dir, n, files, repo))
}

/// The Makefiles that include the file `path`, each with its directory,
/// where make runs. `None` if they can't all be told or read.
fn includers(
    path: &str,
    files: &[FileVersions],
    repo: &dyn RepoFiles,
) -> Option<Vec<(String, Makefile)>> {
    let (dir, own) = split_path(path);
    let is_candidate = |p: &str| {
        let (d, n) = split_path(p);
        p != path && (MAIN.contains(&n) || (d == dir && n.ends_with(".mk")))
    };
    let mut unchanged = repo.files_named(&MAIN.map(String::from))?;
    unchanged.extend(repo.files_in(dir.trim_end_matches('/'))?);
    unchanged.retain(|p| is_candidate(p) && !files.iter().any(|f| f.path == p));
    unchanged.sort();
    unchanged.dedup();
    let texts = if unchanged.is_empty() {
        Vec::new()
    } else {
        repo.read(&unchanged)
    };
    if texts.len() != unchanged.len() {
        return None;
    }
    let mut all: Vec<(&str, Cow<str>)> = Vec::new();
    for f in files.iter().filter(|f| is_candidate(f.path)) {
        all.push((f.path, Cow::Borrowed(f.merged)));
    }
    for (p, text) in unchanged.iter().zip(texts) {
        all.push((p, Cow::Owned(text?)));
    }

    let mut found = Vec::new();
    // The other files that a Makefile includes, with the directory it runs in.
    let mut nested: Vec<(&str, String)> = Vec::new();
    for (p, text) in &all {
        if text.len() > MAX_FILE_BYTES {
            return None;
        }
        let words = included(text)?;
        let (at, name) = split_path(p);
        if !words.iter().any(|w| split_path(w).1 == own) {
            if MAIN.contains(&name) {
                for word in &words {
                    nested.push((at, resolve(at, word)?));
                }
            }
            continue;
        }
        // One that is included itself, or includes more, may get the name from
        // there.
        let [word] = words.as_slice() else {
            return None;
        };
        if !MAIN.contains(&name) || resolve(at, word)? != path {
            return None;
        }
        found.push((at.to_string(), scan(text)?));
    }

    // One of those may include `path` too. Then nothing is said, as what the
    // Makefile and the files between them define is not put together.
    let mut seen = HashSet::new();
    while let Some((at, p)) = nested.pop() {
        if !seen.insert((at, p.clone())) {
            continue;
        }
        let text = match files.iter().find(|f| f.path == p) {
            Some(f) => Cow::Borrowed(f.merged),
            None => Cow::Owned(repo.read(std::slice::from_ref(&p)).pop()??),
        };
        if text.len() > MAX_FILE_BYTES {
            return None;
        }
        for word in included(&text)? {
            if split_path(&word).1 == own {
                return None;
            }
            nested.push((at, resolve(at, &word)?));
        }
    }
    Some(found)
}

/// The files that `text` includes; `None` if a variable or a glob names one.
fn included(text: &str) -> Option<Vec<String>> {
    let mut found = Vec::new();
    if !text.contains("include") {
        return Some(found);
    }
    for (_, line) in logical_lines(text) {
        if line.contains("include") && has_word(&line, "eval") {
            return None;
        }
        let (word, rest) = first_word(line.trim());
        if is_include(word) {
            let rest = rest.split('#').next().unwrap_or(rest);
            if rest.contains(['$', '*', '?', '[', '\\', '~']) {
                return None;
            }
            found.extend(rest.split_whitespace().map(String::from));
        }
    }
    Some(found)
}

fn is_include(word: &str) -> bool {
    matches!(word, "include" | "-include" | "sinclude")
}

/// The repository path of `word` seen from `dir`; `None` if outside.
fn resolve(dir: &str, word: &str) -> Option<String> {
    if word.starts_with('/') {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    for part in dir.split('/').chain(word.split('/')) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

/// The lines of `text` with their numbers, each joined with the next ones
/// while it ends in a backslash.
fn logical_lines(text: &str) -> impl Iterator<Item = (usize, Cow<'_, str>)> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.lines().zip(1..);
    std::iter::from_fn(move || {
        let (first, number) = lines.next()?;
        let Some(start) = continued(first) else {
            return Some((number, Cow::Borrowed(first)));
        };
        let mut joined = start.to_string();
        for (next, _) in lines.by_ref() {
            joined.push(' ');
            let Some(part) = continued(next) else {
                joined.push_str(next);
                break;
            };
            joined.push_str(part);
        }
        Some((number, Cow::Owned(joined)))
    })
}

/// `line` without the backslash that continues it; `None` if none does.
fn continued(line: &str) -> Option<&str> {
    let slashes = line.len() - line.trim_end_matches('\\').len();
    (slashes % 2 == 1).then(|| line.strip_suffix('\\'))?
}

fn first_word(text: &str) -> (&str, &str) {
    text.split_once(char::is_whitespace).unwrap_or((text, ""))
}

/// The first of the ASCII characters `stops` outside `$(…)` and `${…}`, and
/// not a `\#`. `None` if such a reference is not closed.
fn find(text: &str, stops: &[u8]) -> Option<Option<usize>> {
    let bytes = text.as_bytes();
    let mut i = 0;
    let mut slashes = 0;
    while let Some(&c) = bytes.get(i) {
        if c == b'$' {
            i = match bytes.get(i + 1) {
                Some(b'(') => closing(bytes, i + 1, b'(', b')')? + 1,
                Some(b'{') => closing(bytes, i + 1, b'{', b'}')? + 1,
                _ => i + 2,
            };
            slashes = 0;
            continue;
        }
        if stops.contains(&c) && (c != b'#' || slashes % 2 == 0) {
            return Some(Some(i));
        }
        slashes = if c == b'\\' { slashes + 1 } else { 0 };
        i += 1;
    }
    Some(None)
}

/// Where the bracket at `start` closes.
fn closing(bytes: &[u8], start: usize, open: u8, close: u8) -> Option<usize> {
    let mut depth = 0usize;
    for (i, &c) in bytes.iter().enumerate().skip(start) {
        if c == open {
            depth += 1;
        } else if c == close {
            depth = depth.checked_sub(1)?;
            if depth == 0 {
                return Some(i);
            }
        }
    }
    None
}

/// `text` before the first of `stops` (see [`find`]), and what follows it.
fn cut<'a>(text: &'a str, stops: &[u8]) -> Option<(&'a str, Option<&'a str>)> {
    Some(match find(text, stops)? {
        Some(at) => (text.get(..at)?, text.get(at + 1..)),
        None => (text, None),
    })
}

/// Read a Makefile. `None` if it has anything that may define targets in a way
/// this doesn't follow, or that it doesn't know.
fn scan(text: &str) -> Option<Makefile> {
    let mut found = Makefile::default();
    // How many conditionals (`ifdef`) are open.
    let mut depth = 0usize;
    // Whether a line with a tab belongs to the last rule.
    let mut in_rule = false;
    for (number, line) in logical_lines(text) {
        if in_rule && line.starts_with('\t') {
            if has_word(&line, "eval") {
                return None;
            }
            let recipe = line.trim();
            if !recipe.is_empty() {
                let rule = found.rules.last_mut()?;
                // A conditional may be open inside a recipe too.
                let is_plain = depth == 0 && matches!(line, Cow::Borrowed(_));
                if let Some(names) = made_by_submake(recipe).filter(|_| is_plain) {
                    rule.submakes.push(Submake {
                        line: number,
                        at: rule.recipe.len(),
                        names: names.into_iter().map(String::from).collect(),
                    });
                }
                rule.recipe.push(recipe.to_string());
            }
            continue;
        }
        let code = cut(&line, b"#")?.0.trim();
        if code.is_empty() {
            continue;
        }
        if line.starts_with('\t') || code.starts_with('!') || has_word(code, "eval") {
            return None;
        }
        let (word, rest) = first_word(code);
        match word {
            "ifeq" | "ifneq" | "ifdef" | "ifndef" => {
                depth += 1;
                continue;
            }
            "else" if depth > 0 => continue,
            "endif" => {
                depth = depth.checked_sub(1)?;
                continue;
            }
            "else" | "define" | "endef" | "load" | "-load" | "vpath" => return None,
            // BSD make.
            ".if" | ".ifdef" | ".ifndef" | ".ifmake" | ".ifnmake" | ".elif" | ".else"
            | ".endif" | ".for" | ".endfor" | ".include" | ".-include" | ".sinclude" => {
                return None
            }
            _ if is_include(word) => {
                if depth > 0 {
                    return None;
                }
                found.includes.push(rest.trim().to_string());
                in_rule = false;
                continue;
            }
            _ => {}
        }
        found.alters_make |= alters_make(code);
        in_rule = match statement(code)? {
            Statement::Value(value) => {
                found.values.push(value.to_string());
                false
            }
            Statement::Export => false,
            Statement::Rule(targets, rest) => {
                found.rules.push(rule(number, targets, rest, depth == 0)?);
                true
            }
        };
    }
    (depth == 0).then_some(found)
}

/// Whether a line outside the recipes has a variable that says what `$(MAKE)`
/// runs, or with which options.
fn alters_make(code: &str) -> bool {
    const NAMES: [&str; 6] = [
        "MAKE",
        "MAKEFLAGS",
        "GNUMAKEFLAGS",
        "MFLAGS",
        "MAKEOVERRIDES",
        "MAKEFILES",
    ];
    // `MAKEFLAGS+=-i` has the piece `MAKEFLAGS+`.
    (code.contains("MAKE") || code.contains("MFLAGS"))
        && pieces(code).any(|w| NAMES.contains(&w.trim_end_matches('+')))
}

enum Statement<'a> {
    /// An assignment, with its value.
    Value(&'a str),
    /// `export NAME` and the like.
    Export,
    /// The targets, and what follows the colon.
    Rule(&'a str, &'a str),
}

/// Read a line that is neither a directive nor part of a recipe.
fn statement(code: &str) -> Option<Statement<'_>> {
    let mut rest = code;
    let mut modified = false;
    loop {
        let (word, after) = first_word(rest);
        match word {
            "override" | "export" | "unexport" | "private" | "undefine" => {
                modified = true;
                rest = after.trim_start();
            }
            "define" => return None,
            _ => break,
        }
    }
    let Some(at) = find(rest, b":=")? else {
        return modified.then_some(Statement::Export);
    };
    let (left, right) = (rest.get(..at)?, rest.get(at..)?);
    let after = right.trim_start_matches(':');
    let Some(value) = after.strip_prefix('=') else {
        let plain = !modified && right.len() - after.len() <= 2;
        return plain.then_some(Statement::Rule(left, after));
    };
    let name = left.trim_end_matches(['?', '+', '!']).trim();
    let known = !name.is_empty()
        && !name.contains(char::is_whitespace)
        && !matches!(name, "VPATH" | ".RECIPEPREFIX" | "MAKEFILES");
    known.then_some(Statement::Value(value))
}

/// Read the rule `targets: rest`; `certain` unless it is in a conditional.
fn rule(line: usize, targets: &str, rest: &str, certain: bool) -> Option<Rule> {
    // `a b &: c` makes both at once.
    let targets = targets.strip_suffix('&').unwrap_or(targets);
    let targets: Vec<String> = targets
        .split_whitespace()
        .map(|t| normal(t).to_string())
        .collect();
    let readable = |t: &String| t != ".DEFAULT" && t.chars().all(|c| is_name_char(c) || c == '%');
    if targets.is_empty() || !targets.iter().all(readable) {
        return None;
    }
    let (needs, recipe) = cut(rest, b";")?;
    let special = targets.iter().any(|t| t.starts_with('.'));
    if special && needs.contains('$') {
        return None; // `.PHONY: $(NAMES)` may name anything
    }
    // `a: X = b` sets a variable, `a.o: %.o: %.c` is a static pattern rule.
    let simple = find(needs, b":=")?.is_none();
    let defines = certain && simple && !targets.iter().any(|t| t.contains('%'));
    let words = || needs.split_whitespace().filter(|w| *w != "|");
    let plain = words().all(|w| w.chars().all(is_name_char));
    Some(Rule {
        line,
        defines,
        certain: defines && plain && !special,
        needs: if plain {
            words().map(|w| normal(w).to_string()).collect()
        } else {
            pieces(needs).map(String::from).collect()
        },
        recipe: recipe
            .map(str::trim)
            .filter(|r| !r.is_empty())
            .map(String::from)
            .into_iter()
            .collect(),
        submakes: Vec::new(),
        targets,
    })
}

// ---------------------------------------------------------------------------
// Workflows

fn is_workflow(path: &str) -> bool {
    path.strip_prefix(".github/workflows/").is_some_and(|name| {
        !name.contains('/') && (name.ends_with(".yml") || name.ends_with(".yaml"))
    })
}

/// One target of a `make` in a workflow.
struct Use {
    job: String,
    /// The line of the command, from 1.
    line: usize,
    name: String,
}

/// A workflow of the merge; each version is read at most once.
struct Workflow<'a> {
    file: &'a FileVersions<'a>,
    uses: [OnceCell<Option<Vec<Use>>>; 4],
    readable: OnceCell<bool>,
}

impl<'a> Workflow<'a> {
    fn new(file: &'a FileVersions<'a>) -> Self {
        Workflow {
            file,
            uses: Default::default(),
            readable: OnceCell::new(),
        }
    }

    fn versions(&self) -> [&'a str; 4] {
        let f = self.file;
        [f.base, f.ours, f.theirs, f.merged]
    }

    fn version(&self, v: usize) -> &'a str {
        self.versions().get(v).copied().unwrap_or("")
    }

    fn is_small(&self) -> bool {
        self.versions().iter().all(|t| t.len() <= MAX_FILE_BYTES)
    }

    /// How many lines of version `v` have a `make` and `name`.
    fn mentions(&self, name: &str, v: usize) -> usize {
        let text = self.version(v);
        if !text.contains(name) {
            return 0;
        }
        logical_lines(text)
            .filter(|l| !is_comment(l) && l.1.contains("make") && has_word(&l.1, name))
            .count()
    }

    /// See [`make_uses`].
    fn uses(&self, v: usize) -> Option<&[Use]> {
        let read = || make_uses(self.version(v));
        self.uses.get(v)?.get_or_init(read).as_deref()
    }

    /// Whether each version is in the subset of YAML that the structural merge
    /// reads: no anchors, duplicate keys, tabs or conflict markers.
    fn is_readable(&self) -> bool {
        let readable = |text: &str| {
            let text = match text.ends_with('\n') {
                true => Cow::Borrowed(text),
                false => Cow::Owned(format!("{text}\n")),
            };
            matches!(yaml::merge(&text, &text, &text), Structured::Clean(_))
        };
        *self.readable.get_or_init(|| {
            let mut versions = self.versions().into_iter();
            versions.all(|t| t.is_empty() || readable(t))
        })
    }
}

/// Whether a line of [`logical_lines`] is only a comment. In a shell a
/// backslash doesn't continue one, so a joined line is more than that.
fn is_comment((_, line): &(usize, Cow<str>)) -> bool {
    matches!(line, Cow::Borrowed(l) if l.trim_start().starts_with('#'))
}

/// The targets that the steps of a workflow certainly make with the Makefile
/// at the root. `None` if the workflow can't be read with certainty.
fn make_uses(text: &str) -> Option<Vec<Use>> {
    const UNCLEAR: [&str; 4] = ["{%", "workflow_call", "MAKEFLAGS", "MAKEFILES"];
    if UNCLEAR.iter().any(|w| text.contains(w)) {
        return None;
    }
    let mut out = Vec::new();
    for job in parse_jobs(text)? {
        if job.skipped || job.steps.iter().any(Step::replaces_files) {
            continue;
        }
        // What ran before, and may have created a file.
        let mut earlier: Vec<String> = Vec::new();
        for step in job.steps {
            let mut reading = !step.skipped;
            let lines = logical_lines(step.run.as_deref().unwrap_or(""));
            for (number, line) in lines.filter(|l| !is_comment(l)) {
                let Some(commands) = commands(&line).filter(|_| reading) else {
                    reading = false;
                    earlier.push(line.into_owned());
                    continue;
                };
                for command in commands {
                    reading = reading && !changes_context(command);
                    let Some(names) = made_by(command).filter(|_| reading) else {
                        earlier.push(command.to_string());
                        continue;
                    };
                    for name in names {
                        if !earlier.iter().any(|t| has_path(t, name)) {
                            out.push(Use {
                                job: job.id.clone(),
                                line: step.above + number,
                                name: name.to_string(),
                            });
                        }
                    }
                }
            }
            earlier.extend(step.with);
        }
    }
    Some(out)
}

/// The commands of a shell line that has nothing but plain words and `&&`.
fn commands(line: &str) -> Option<Vec<&str>> {
    let plain = |c: char| is_name_char(c) || matches!(c, '=' | ':' | ',' | ' ' | '\t');
    let commands: Vec<&str> = line.split("&&").map(str::trim).collect();
    let all = commands.iter().all(|c| c.chars().all(plain));
    all.then_some(commands)
}

/// Whether a command may change the directory, what `make` means, or whether
/// the later ones run.
fn changes_context(command: &str) -> bool {
    let mut words = command.split_whitespace();
    match words.next().unwrap_or("") {
        "cd" | "pushd" | "popd" | "test" | "exit" | "return" | "if" | "for" | "while" | "until"
        | "case" | "function" | "source" | "." | "exec" | "eval" | "trap" | "alias" | "export" => {
            true
        }
        "set" => words.any(|w| w.starts_with('+')),
        _ => false,
    }
}

/// The targets of a `make` with nothing but plain target names.
fn made_by(command: &str) -> Option<Vec<&str>> {
    plain_names(command.strip_prefix("make")?)
}

/// The same for a recipe line with `$(MAKE)`.
fn made_by_submake(line: &str) -> Option<Vec<&str>> {
    let rest = line.strip_prefix("$(MAKE)");
    plain_names(rest.or_else(|| line.strip_prefix("${MAKE}"))?)
}

/// The words after a command, if all are plain target names.
fn plain_names(rest: &str) -> Option<Vec<&str>> {
    let names: Vec<&str> = rest.strip_prefix([' ', '\t'])?.split_whitespace().collect();
    let plain = |n: &&str| is_plain(n) && n.chars().all(is_name_char);
    names.iter().all(plain).then_some(names)
}

/// Whether `text` has the path `name`, also inside a longer path.
fn has_path(text: &str, name: &str) -> bool {
    let name = format!("/{name}/");
    pieces(text).any(|w| format!("/{w}/").contains(&name))
}

#[derive(Default)]
struct Step {
    /// The script, and the number of the line above its first one.
    run: Option<String>,
    above: usize,
    /// Its `run` is not read: elsewhere, never run, or allowed to fail.
    skipped: bool,
    checkout: bool,
    /// Its `with:` sets `path`, `repository` or `ref`.
    placed: bool,
    /// The values of its `with:`.
    with: Vec<String>,
}

impl Step {
    /// Whether later steps may see another Makefile than this commit's.
    fn replaces_files(&self) -> bool {
        (self.checkout && self.placed)
            || (self.run.as_ref()).is_some_and(|run| REPLACES_FILES.iter().any(|c| run.contains(c)))
    }
}

#[derive(Default)]
struct Job {
    id: String,
    /// Its steps are not read, as in [`Step::skipped`].
    skipped: bool,
    steps: Vec<Step>,
}

/// The value of a key.
struct Value {
    text: String,
    /// The number of the line above its first one.
    above: usize,
    /// It has escapes, or is folded, which is not read.
    unclear: bool,
}

/// An open key or list item (`-`) around the current line.
struct Open<'a> {
    /// Twice the column, plus one for an item: the items of a list may be at
    /// the column of its key.
    rank: usize,
    key: &'a str,
    /// It has a value on its own line, so nothing may be nested in it.
    valued: bool,
}

fn open<'a>(stack: &mut Vec<Open<'a>>, rank: usize, key: &'a str) -> Option<()> {
    while stack.last().is_some_and(|o| o.rank >= rank) {
        stack.pop();
    }
    if stack.last().is_some_and(|o| o.valued) {
        return None;
    }
    stack.push(Open {
        rank,
        key,
        valued: false,
    });
    Some(())
}

fn path<'a>(stack: &[Open<'a>]) -> Vec<&'a str> {
    stack.iter().map(|o| o.key).collect()
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

/// The jobs of a workflow. `None` if it can't be read with certainty, or its
/// steps run elsewhere by default. The same line scanner as in `npm_scripts`.
fn parse_jobs(text: &str) -> Option<Vec<Job>> {
    let mut jobs: Vec<Job> = Vec::new();
    let mut stack: Vec<Open> = Vec::new();
    let text = text.trim_start_matches('\u{feff}');
    let mut lines = (1..).zip(text.lines()).peekable();
    while let Some((number, line)) = lines.next() {
        let line = line.trim_end();
        let mut column = indent(line);
        let mut rest = line.trim_start_matches(' ');
        if rest.is_empty() || rest.starts_with('#') || (line == "---" && stack.is_empty()) {
            continue;
        }
        // The column that a block scalar's lines are deeper than.
        let mut owner = column;
        let mut is_item = false;
        while let Some(item) = rest
            .strip_prefix('-')
            .filter(|item| item.is_empty() || item.starts_with(' '))
        {
            open(&mut stack, 2 * column + 1, "-")?;
            if let ["jobs", _, "steps", "-"] = path(&stack).as_slice() {
                jobs.last_mut()?.steps.push(Step::default());
            }
            owner = column;
            is_item = true;
            let item = item.trim_start();
            column += rest.len() - item.len();
            rest = item;
        }
        if rest.is_empty() || rest.starts_with('#') {
            continue;
        }
        let is_flow = rest.starts_with(['{', '[']);
        let (key, value) = match is_flow {
            true => (None, rest),
            false => yaml_split_key(rest),
        };
        if let Some(key) = key {
            open(&mut stack, 2 * column, key.trim_end())?;
            owner = column;
        } else if !is_item || (is_flow && path(&stack).ends_with(&["steps", "-"])) {
            return None;
        }
        let value = if is_yaml_block_header(value) {
            let mut body = Vec::new();
            while let Some((_, line)) =
                lines.next_if(|(_, l)| l.trim().is_empty() || indent(l) > owner)
            {
                body.push(line.trim_end());
            }
            Value {
                text: body.join("\n"),
                above: number,
                unclear: value.starts_with('>'),
            }
        } else {
            let (text, unclear) = scalar(value)?;
            Value {
                text,
                above: number - 1,
                unclear,
            }
        };
        let valued = !value.text.is_empty();
        if key.is_some() {
            set(&mut jobs, &path(&stack), value)?;
        }
        stack.last_mut()?.valued = valued;
    }
    Some(jobs)
}

/// The value of a one-line scalar, and whether it has escapes that are not
/// read. `None` for an unclosed quote, or text after the closing one.
fn scalar(value: &str) -> Option<(String, bool)> {
    let Some((content, after)) = yaml_quoted(value) else {
        return Some((yaml_uncommented(value).to_string(), false));
    };
    // Without a closing quote the content is the rest of the line.
    if content.len() + 1 == value.len() || !yaml_uncommented(after).is_empty() {
        return None;
    }
    Some(match value.starts_with('\'') {
        true => (content.replace("''", "'"), false),
        false => (content.to_string(), content.contains('\\')),
    })
}

/// Whether a setting of `defaults: run:`, or of a step, has its commands run in
/// another directory or by another shell.
fn is_elsewhere(key: &str, value: &str) -> bool {
    match key {
        "working-directory" => true,
        "shell" => !matches!(value, "bash" | "sh"),
        _ => false,
    }
}

/// Whether the key means that a step or job never runs, or may fail.
fn is_optional(key: &str, value: &str) -> bool {
    match key {
        "continue-on-error" => value != "false",
        "if" => matches!(value, "false" | "${{ false }}"),
        _ => false,
    }
}

/// Keep what the check needs of one key. `None` for an inline value where a
/// block is expected, and for a default that has all steps run elsewhere.
fn set(jobs: &mut Vec<Job>, path: &[&str], value: Value) -> Option<()> {
    let text = value.text.as_str();
    match path {
        ["jobs" | "defaults"]
        | ["defaults", "run"]
        | ["jobs", _]
        | ["jobs", _, "steps" | "defaults"]
        | ["jobs", _, "defaults", "run"]
        | ["jobs", _, "steps", "-", "with"]
            if !text.is_empty() =>
        {
            return None
        }
        ["defaults", "run", key] if is_elsewhere(key, text) => return None,
        ["jobs", id] => {
            let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-');
            if id.is_empty() || !id.chars().all(plain) {
                return None; // templated
            }
            jobs.push(Job {
                id: id.to_string(),
                ..Job::default()
            });
        }
        ["jobs", _, "defaults", "run", key] => {
            jobs.last_mut()?.skipped |= is_elsewhere(key, text);
        }
        ["jobs", _, "steps", "-", rest @ ..] => {
            let step = jobs.last_mut()?.steps.last_mut()?;
            match rest {
                // An inline value, or a second `run`.
                ["run"] if text.starts_with(['{', '[']) || step.run.is_some() => return None,
                ["run"] => {
                    step.skipped |= value.unclear;
                    step.above = value.above;
                    step.run = Some(value.text);
                }
                ["uses"] => step.checkout = text.contains("checkout"),
                ["with", key] => {
                    step.placed |= matches!(*key, "path" | "repository" | "ref");
                    step.with.push(value.text);
                }
                [key] => step.skipped |= is_elsewhere(key, text) || is_optional(key, text),
                _ => {}
            }
        }
        ["jobs", _, key] => jobs.last_mut()?.skipped |= is_optional(key, text),
        _ => {}
    }
    Some(())
}
