//! A new `var.region`, `local.x`, `null_resource.web` or `module.n.id` in
//! Terraform after the other side renamed or removed what it names (beads
//! yonk-1lp83.228 and yonk-1lp83.382).
//!
//! All `.tf` files of one directory are one module. One side renames
//! `variable "region"` in `variables.tf`, the other adds `value = var.region`
//! to `main.tf`. The merge is clean, but Terraform refuses the module with
//! "Reference to undeclared input variable" ("undeclared local value" for a
//! `local.x`, "undeclared resource" for a `null_resource.web`). Each lost name
//! is one [`FindingKind::BrokenReference`], at the first file, by path, to which
//! the other side added a use.
//!
//! A name is lost if base and the adding side declare it, and the removing
//! side, the merge and the unchanged files of the directory don't. The removing
//! side must not use it any more: otherwise it was broken before the merge.
//!
//! An `output` is used from another directory: `module.n.id` is the output `id`
//! of the directory that `module "n"` has as its `source`, a plain path that
//! starts with `./` or `../`. Without the output, Terraform says "Unsupported
//! attribute". The adding side and the merge must both have exactly one
//! `module "n"` in the directory of the use, and both must call the directory
//! that lost the output.
//!
//! A small scanner reads the files, and only when the texts allow a finding.
//! For variables and local values, one side changed a file whose base has the
//! word `variable` or `locals`, and the other changed one with `var.` or
//! `local.`. For resources and outputs, a line such as `resource "T" "N"` went
//! away from a file, and the other side changed one with `T.N` (`module.` and
//! `.id` for an output). The files of the adding side and the merge are read
//! only when a declaration went away, and the repository is asked only when
//! there is something to report.
//!
//! # What is missed
//!
//! Whatever can't be told with certainty gives no finding:
//!
//! - A directory whose files are not all known through
//!   [`RepoFiles::files_in`], or with a `.tf` file that can't be read: too
//!   large, a path with spaces, conflict markers, or syntax the scanner doesn't
//!   know.
//! - A directory with a `.tf.json` or override file, or with files of OpenTofu
//!   (`.tofu`) or Terragrunt (`terragrunt.hcl`), which may declare the name.
//! - A `${var.region}` in a heredoc, and any use in `provider`, `providers`,
//!   `required_providers`, `depends_on` or `ignore_changes`: `local.x` may be a
//!   configuration of the provider `local` there, or an attribute.
//! - A directory where `var` or `local` may be a name of its own, as in
//!   `[for var in xs : var.id]` or `dynamic "var"`, or is not followed by a
//!   plain name (`var["region"]`).
//! - A resource or output used in an argument with `try` or `can`, or whose
//!   first word (`null_resource`, `module`) is also bound by a `for`, a
//!   `dynamic` or an `iterator` in the file.
//! - `null_resource.web.id` where the resource has `count` or `for_each`, and
//!   `module.n.id` where the call has: that was broken before the merge.
//! - `module.n[0].id`, `module.n[*].id`, a `module.n` whose call was removed,
//!   `resource.null_resource.web`, and a name written with spaces around its
//!   dots.
//! - A resource or output whose first line is not `resource "T" "N"` or
//!   `output "id"` with the quotes, and `from` and `to` in `moved`, `removed`
//!   and `import` blocks.
//! - A module whose `source` is a registry, Git or other address.
//! - A name that the removing side still uses somewhere.
//! - Uses in `.tftest.hcl` and `.tfvars` files, and arguments of a `module`
//!   block that calls the directory.
//!
//! Known limit: a `.tf` file that is generated or ignored by Git is not seen,
//! so a name declared only there looks undeclared.

use super::{FileVersions, Finding, FindingKind, MergeSide, RepoFiles, MAX_FILE_BYTES};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashSet};

/// Deepest nesting of blocks, and of `${` in strings, read; a deeper file is
/// not judged.
const MAX_DEPTH: usize = 64;

/// Arguments whose value names providers, resources or attributes.
const NOT_VALUES: [&str; 4] = ["provider", "providers", "depends_on", "ignore_changes"];

/// Words before a dot that are not a resource type.
const NOT_TYPES: [&str; 9] = [
    "action",
    "count",
    "data",
    "each",
    "ephemeral",
    "path",
    "resource",
    "self",
    "terraform",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Kind<'a> {
    Var,
    Local,
    /// A resource of this type.
    Resource(&'a str),
    /// An output, where it is declared.
    Output,
    /// An output, where it is used: of the module call with this name.
    Module(&'a str),
}

impl<'a> Kind<'a> {
    /// The variable or local value that `word` starts a reference to. A file
    /// with such a word in another place can't be read.
    fn of(word: &str) -> Option<Self> {
        match word {
            "var" => Some(Kind::Var),
            "local" => Some(Kind::Local),
            _ => None,
        }
    }

    /// What is before the last dot of a reference.
    fn root(self) -> Cow<'a, str> {
        match self {
            Kind::Var => "var".into(),
            Kind::Local => "local".into(),
            Kind::Resource(of) => of.into(),
            Kind::Output => "output".into(),
            Kind::Module(call) => format!("module.{call}").into(),
        }
    }

    /// The first word of a reference.
    fn first_word(self) -> &'a str {
        match self {
            Kind::Var => "var",
            Kind::Local => "local",
            Kind::Resource(of) => of,
            Kind::Output => "output",
            Kind::Module(_) => "module",
        }
    }

    fn noun(self) -> &'static str {
        match self {
            Kind::Var => "variable",
            Kind::Local => "local value",
            Kind::Resource(_) => "resource",
            Kind::Output | Kind::Module(_) => "output",
        }
    }
}

/// What a reference names: `var.region` is `(Kind::Var, "region")`.
type Name<'a> = (Kind<'a>, &'a str);

struct Decl<'a> {
    name: Name<'a>,
    /// The text of the block, or the value of the local.
    body: &'a str,
    /// Whether it has `count` or `for_each`.
    counted: bool,
}

/// A `module` block.
struct Call<'a> {
    name: &'a str,
    /// Its `source`, if that is a plain relative path.
    source: Option<&'a str>,
    /// Whether it has `count` or `for_each`.
    counted: bool,
}

struct Use<'a> {
    name: Name<'a>,
    /// Its offset in [`Scan::text`].
    at: usize,
    /// Whether it certainly is a reference to what `name` says.
    certain: bool,
    /// Whether an attribute of a resource follows: `null_resource.web.id`.
    member: bool,
}

/// One version of a file.
struct Scan<'a> {
    text: &'a str,
    decls: Vec<Decl<'a>>,
    /// The uses of variables and local values.
    uses: Vec<Use<'a>>,
    /// The uses of resources and of outputs of modules.
    refs: Vec<Use<'a>>,
    calls: Vec<Call<'a>>,
}

impl<'a> Scan<'a> {
    fn uses_of<'s>(&'s self, name: Name<'s>) -> impl Iterator<Item = &'s Use<'a>> {
        let list = match name.0 {
            Kind::Var | Kind::Local => &self.uses,
            _ => &self.refs,
        };
        list.iter().filter(move |u| u.name == name)
    }

    fn declares(&self, name: Name) -> bool {
        self.decls.iter().any(|d| d.name == name)
    }

    fn mentions(&self, name: Name) -> bool {
        self.uses_of(name).next().is_some()
    }

    /// The line, from 1, of the first certain use of `name`.
    fn use_line(&self, name: Name) -> Option<usize> {
        let first = self.uses_of(name).find(|u| u.certain)?;
        Some(1 + self.text.get(..first.at)?.matches('\n').count())
    }
}

/// All versions of one file.
struct Versions<'a> {
    path: &'a str,
    base: Scan<'a>,
    removing: Scan<'a>,
    adding: Scan<'a>,
    merged: Scan<'a>,
}

impl<'a> Versions<'a> {
    fn read(f: &FileVersions<'a>, remover: MergeSide) -> Option<Self> {
        Some(Versions {
            path: f.path,
            base: scan(f.base)?,
            removing: scan(text_of(f, remover))?,
            adding: scan(text_of(f, remover.other()))?,
            merged: scan(f.merged)?,
        })
    }

    /// The line of the first use of `name` if the adding side added one here.
    fn added_use(&self, name: Name) -> Option<usize> {
        let added = self.adding.uses_of(name).filter(|u| u.certain).count();
        let had = self.base.uses_of(name).count();
        (added > had).then(|| self.merged.use_line(name)).flatten()
    }
}

/// The changed files of each directory, by path.
type Modules<'f, 'a> = BTreeMap<&'a str, Vec<&'f FileVersions<'a>>>;

/// Push a finding onto `out` for each variable, local value, resource and
/// output that one side removed while the other side added a use of it.
pub(super) fn run(files: &[FileVersions], repo: Option<&dyn RepoFiles>, out: &mut Vec<Finding>) {
    let Some(repo) = repo else { return };
    let mut modules = Modules::new();
    for f in files {
        let (dir, name) = split_path(f.path);
        if is_module_file(name) {
            modules.entry(dir).or_default().push(f);
        }
    }
    let small = |t: &str| t.len() <= MAX_FILE_BYTES;
    modules.retain(|_, module| {
        module.sort_by_key(|f| f.path);
        let mut texts = module
            .iter()
            .flat_map(|f| [f.base, f.ours, f.theirs, f.merged]);
        texts.all(small)
    });
    for remover in [MergeSide::Ours, MergeSide::Theirs] {
        for (dir, module) in &modules {
            let values = may_break(module, remover);
            let resources = may_break_resource(module, remover);
            if !values && !resources {
                continue;
            }
            let wanted = |kind: Kind| match kind {
                Kind::Var | Kind::Local => values,
                Kind::Resource(_) => resources,
                Kind::Output | Kind::Module(_) => false,
            };
            // `None`: something in the module can't be read with certainty.
            let found = check_module(dir, module, remover, wanted, files, repo);
            out.extend(found.unwrap_or_default());
        }
        check_outputs(&modules, remover, files, repo, out);
    }
}

/// The directory of `path`, without a slash at its end, and the file name.
fn split_path(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

/// Whether Terraform reads the file `name` as a part of the module.
fn is_module_file(name: &str) -> bool {
    name.ends_with(".tf") && !name.starts_with('.')
}

/// Whether the file `name` may declare or replace what the scanner can't see.
fn hides_declarations(name: &str) -> bool {
    let endings = [".tf.json", "_override.tf", ".tofu", ".tofu.json"];
    matches!(name, "override.tf" | "terragrunt.hcl") || endings.iter().any(|e| name.ends_with(e))
}

fn text_of<'a>(f: &FileVersions<'a>, side: MergeSide) -> &'a str {
    match side {
        MergeSide::Ours => f.ours,
        MergeSide::Theirs => f.theirs,
    }
}

/// Whether the texts alone allow that `remover` removed a variable or local
/// value and the other side added a use. Nothing is scanned before this.
fn may_break(module: &[&FileVersions], remover: MergeSide) -> bool {
    let changed_with = |side: MergeSide, in_base: bool, words: [&str; 2]| {
        module.iter().any(|f| {
            let text = text_of(f, side);
            let searched = if in_base { f.base } else { text };
            text != f.base && words.iter().any(|w| searched.contains(w))
        })
    };
    changed_with(remover, true, ["variable", "locals"])
        && changed_with(remover.other(), false, ["var.", "local."])
}

/// [`may_break`] for resources.
fn may_break_resource(module: &[&FileVersions], remover: MergeSide) -> bool {
    let gone = gone_headers(module, remover, "resource");
    !gone.is_empty()
        && changed_texts(module, remover.other())
            .any(|text| dotted(text).any(|pair| gone.contains(&pair)))
}

/// The versions of `side` that differ from base.
fn changed_texts<'a: 'm, 'm>(
    module: &'m [&FileVersions<'a>],
    side: MergeSide,
) -> impl Iterator<Item = &'a str> + 'm {
    let texts = module.iter().map(move |f| (f.base, text_of(f, side)));
    texts.filter(|(base, text)| base != text).map(|(_, t)| t)
}

/// The labels of the `keyword` blocks whose first line `remover` took out of a
/// file.
fn gone_headers<'a>(
    module: &[&FileVersions<'a>],
    remover: MergeSide,
    keyword: &'static str,
) -> HashSet<(&'a str, &'a str)> {
    let mut gone = HashSet::new();
    for f in module {
        let text = text_of(f, remover);
        if text != f.base {
            let has: HashSet<_> = headers(text, keyword).collect();
            gone.extend(headers(f.base, keyword).filter(|h| !has.contains(h)));
        }
    }
    gone
}

/// The labels of each line like `resource "a" "b"`; the second is empty if
/// there is only one.
fn headers<'a>(text: &'a str, keyword: &'static str) -> impl Iterator<Item = (&'a str, &'a str)> {
    text.lines().filter_map(move |line| {
        let mut parts = line.trim_start().strip_prefix(keyword)?.split('"');
        let blank = |part: Option<&str>| part.is_some_and(|p| p.trim().is_empty());
        if !blank(parts.next()) {
            return None;
        }
        let first = parts.next()?;
        let second = blank(parts.next()).then(|| parts.next()).flatten();
        Some((first, second.unwrap_or_default()))
    })
}

/// The words right before and after each dot.
fn dotted(text: &str) -> impl Iterator<Item = (&str, &str)> {
    let is_end = |c: char| !is_word_char(c);
    let before = text.split('.').filter_map(move |p| p.rsplit(is_end).next());
    let after = text.split('.').filter_map(move |p| p.split(is_end).next());
    before.zip(after.skip(1))
}

/// The names that `remover` no longer declares anywhere in the module.
fn lost_names<'a>(module: &[&FileVersions<'a>], remover: MergeSide) -> Option<BTreeSet<Name<'a>>> {
    let mut had = BTreeSet::new();
    let mut has = HashSet::new();
    for f in module {
        let text = text_of(f, remover);
        if text != f.base {
            had.extend(scan(f.base)?.decls.iter().map(|d| d.name));
            has.extend(scan(text)?.decls.iter().map(|d| d.name));
        }
    }
    had.retain(|name| !has.contains(name));
    Some(had)
}

fn check_module(
    dir: &str,
    module: &[&FileVersions],
    remover: MergeSide,
    wanted: impl Fn(Kind) -> bool,
    files: &[FileVersions],
    repo: &dyn RepoFiles,
) -> Option<Vec<Finding>> {
    let mut lost = lost_names(module, remover)?;
    lost.retain(|&(kind, _)| wanted(kind));
    if lost.is_empty() {
        return None;
    }
    let all: Option<Vec<Versions>> = module.iter().map(|f| Versions::read(f, remover)).collect();
    let all = all?;
    lost.retain(|&name| {
        all.iter().any(|f| f.adding.declares(name))
            && !all.iter().any(|f| f.merged.declares(name))
            && !all.iter().any(|f| f.removing.mentions(name))
            && all.iter().any(|f| f.added_use(name).is_some())
            && !misses_index(name, &all)
    });
    if lost.is_empty() {
        return None;
    }

    let texts = unchanged_texts(dir, files, repo)?;
    for text in &texts {
        let unchanged = scan(text)?;
        lost.retain(|&name| !unchanged.declares(name) && !unchanged.mentions(name));
    }
    let found = lost.iter().filter_map(|&name| {
        let (path, line) = all
            .iter()
            .find_map(|f| Some((f.path, f.added_use(name)?)))?;
        finding(remover, name, &all, path, name, line)
    });
    Some(found.collect())
}

/// Whether the adding side has `null_resource.web.id` for a resource with
/// `count` or `for_each`, which needs an index first.
fn misses_index(name: Name, all: &[Versions]) -> bool {
    let mut decls = all.iter().flat_map(|f| &f.adding.decls);
    decls.any(|d| d.name == name && d.counted)
        && all.iter().any(|f| f.adding.uses_of(name).any(|u| u.member))
}

/// The finding that `remover` took the declaration `lost` out of the module
/// `all`, and the other side added `used` at `line` of the file `path`.
fn finding(
    remover: MergeSide,
    lost: Name,
    all: &[Versions],
    path: &str,
    used: Name,
    line: usize,
) -> Option<Finding> {
    let (kind, plain) = lost;
    let noun = kind.noun();
    let (from, old) = all
        .iter()
        .find_map(|f| Some((f.path, f.base.decls.iter().find(|d| d.name == lost)?)))?;
    let change = match new_name(old, all) {
        Some(new) => format!("renamed the {noun} `{plain}` to `{new}` in {from}"),
        None => format!("removed the {noun} `{plain}` from {from}"),
    };
    Some(Finding {
        path: Some(path.to_string()),
        kind: FindingKind::BrokenReference,
        symbol: plain.to_string(),
        side: Some(remover),
        message: format!(
            "{} {change}, but {} added `{}.{}` (line {line})",
            remover.name(),
            remover.other().name(),
            used.0.root(),
            used.1
        ),
    })
}

/// Push a finding onto `out` for each output that `remover` took out of a
/// directory while the other side added a use of it in one that calls it.
fn check_outputs(
    modules: &Modules,
    remover: MergeSide,
    files: &[FileVersions],
    repo: &dyn RepoFiles,
    out: &mut Vec<Finding>,
) {
    let children: Vec<_> = modules
        .iter()
        .map(|(dir, module)| (*dir, module, gone_headers(module, remover, "output")))
        .filter(|(_, _, gone)| !gone.is_empty())
        .collect();
    if children.is_empty() {
        return;
    }
    // The words after a dot in the files that the other side changed.
    let callers: Vec<(&str, HashSet<&str>)> = modules
        .iter()
        .map(|(dir, module)| {
            let texts = changed_texts(module, remover.other());
            let texts = texts.filter(|t| t.contains("module."));
            (
                *dir,
                texts.flat_map(dotted).map(|(_, after)| after).collect(),
            )
        })
        .collect();
    for (child, module, gone) in children {
        let callers: Vec<_> = callers
            .iter()
            .filter(|(dir, words)| *dir != child && gone.iter().any(|(id, _)| words.contains(id)))
            .filter_map(|(dir, _)| Some((*dir, modules.get(dir)?)))
            .collect();
        if !callers.is_empty() {
            let found = check_child(child, module, &callers, remover, files, repo);
            out.extend(found.unwrap_or_default());
        }
    }
}

/// The findings for the outputs of the directory `child`; `None` if it can't be
/// read with certainty.
fn check_child(
    child: &str,
    module: &[&FileVersions],
    callers: &[(&str, &Vec<&FileVersions>)],
    remover: MergeSide,
    files: &[FileVersions],
    repo: &dyn RepoFiles,
) -> Option<Vec<Finding>> {
    let mut lost = lost_names(module, remover)?;
    lost.retain(|&(kind, _)| kind == Kind::Output);
    if lost.is_empty() {
        return None;
    }
    let all: Option<Vec<Versions>> = module.iter().map(|f| Versions::read(f, remover)).collect();
    let all = all?;
    lost.retain(|&name| {
        all.iter().any(|f| f.adding.declares(name)) && !all.iter().any(|f| f.merged.declares(name))
    });

    let mut found = Vec::new();
    // Read once, and only if a caller has a new use.
    let mut still_declared: Option<HashSet<String>> = None;
    for (dir, caller) in callers {
        let caller: Option<Vec<Versions>> =
            caller.iter().map(|f| Versions::read(f, remover)).collect();
        let Some(caller) = caller else { continue };
        let mut uses = BTreeSet::new();
        for u in caller.iter().flat_map(|f| &f.adding.refs) {
            if matches!(u.name.0, Kind::Module(_)) && lost.contains(&(Kind::Output, u.name.1)) {
                uses.insert(u.name);
            }
        }
        uses.retain(|&name| {
            caller.iter().any(|f| f.added_use(name).is_some())
                && !caller.iter().any(|f| f.removing.mentions(name))
        });
        if uses.is_empty() {
            continue;
        }
        if still_declared.is_none() {
            still_declared = Some(outputs_of(&unchanged_texts(child, files, repo)?)?);
        }
        let Some(texts) = unchanged_texts(dir, files, repo) else {
            continue;
        };
        let unchanged: Option<Vec<Scan>> = texts.iter().map(|t| scan(t)).collect();
        let Some(unchanged) = unchanged else { continue };
        uses.retain(|&(kind, id)| {
            let Kind::Module(call) = kind else {
                return false;
            };
            let merged = caller.iter().map(|f| &f.merged).chain(&unchanged);
            let adding = caller.iter().map(|f| &f.adding).chain(&unchanged);
            !still_declared.as_ref().is_some_and(|s| s.contains(id))
                && !unchanged.iter().any(|s| s.mentions((kind, id)))
                && calls_child(merged, call, dir, child)
                && calls_child(adding, call, dir, child)
        });
        found.extend(uses.iter().filter_map(|&name| {
            let (path, line) = caller
                .iter()
                .find_map(|f| Some((f.path, f.added_use(name)?)))?;
            finding(remover, (Kind::Output, name.1), &all, path, name, line)
        }));
    }
    Some(found)
}

/// The names of the outputs that `texts` declare; `None` if one of them can't
/// be read with certainty.
fn outputs_of(texts: &[String]) -> Option<HashSet<String>> {
    let mut names = HashSet::new();
    for text in texts {
        let decls = scan(text)?.decls;
        let outputs = decls.iter().filter(|d| d.name.0 == Kind::Output);
        names.extend(outputs.map(|d| d.name.1.to_string()));
    }
    Some(names)
}

/// Whether the files `scans` of the directory `dir` have exactly one module
/// call `name`, and it certainly is one of the directory `child`.
fn calls_child<'s, 'a: 's>(
    scans: impl Iterator<Item = &'s Scan<'a>>,
    name: &str,
    dir: &str,
    child: &str,
) -> bool {
    let mut calls = scans.flat_map(|s| &s.calls).filter(|c| c.name == name);
    let (Some(call), None) = (calls.next(), calls.next()) else {
        return false;
    };
    let source = call.source.and_then(|s| target(dir, s));
    !call.counted && source.as_deref() == Some(child)
}

/// The directory that the relative `source` in a file of `dir` spells out.
/// `None` above the repository root.
fn target(dir: &str, source: &str) -> Option<String> {
    let mut parts: Vec<&str> = dir.split('/').filter(|p| !p.is_empty()).collect();
    for part in source.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            _ => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

/// The texts of the module's files that the merge didn't change; `None` unless
/// they are all known and nothing else may declare a name.
fn unchanged_texts(dir: &str, files: &[FileVersions], repo: &dyn RepoFiles) -> Option<Vec<String>> {
    let hides = |path: &str| {
        let (parent, name) = split_path(path);
        parent == dir && hides_declarations(name)
    };
    if files.iter().any(|f| hides(f.path)) {
        return None;
    }
    let mut paths = repo.files_in(dir)?;
    if paths.iter().any(|p| hides(p)) {
        return None;
    }
    paths.retain(|p| is_module_file(split_path(p).1) && !files.iter().any(|f| f.path == p));
    if paths.is_empty() {
        return Some(Vec::new());
    }
    let texts: Vec<String> = repo.read(&paths).into_iter().collect::<Option<_>>()?;
    let complete = texts.len() == paths.len() && texts.iter().all(|t| t.len() <= MAX_FILE_BYTES);
    complete.then_some(texts)
}

/// The name `old` was renamed to: the one new declaration of the removing side
/// with its body, unless another lost one had that body too.
fn new_name<'a>(old: &Decl, all: &[Versions<'a>]) -> Option<&'a str> {
    let alike = |d: &&Decl| d.name.0 == old.name.0 && d.body == old.body;
    let base = || all.iter().flat_map(|f| &f.base.decls);
    let removing = || all.iter().flat_map(|f| &f.removing.decls);
    let mut lost = base()
        .filter(alike)
        .filter(|d| !removing().any(|r| r.name == d.name));
    let mut new = removing()
        .filter(alike)
        .filter(|d| !base().any(|b| b.name == d.name));
    let (_, renamed) = (lost.next()?, new.next()?);
    let certain = !old.body.is_empty()
        && lost.next().is_none()
        && new.next().is_none()
        && all.iter().any(|f| f.merged.declares(renamed.name));
    certain.then_some(renamed.name.1)
}

/// An open block.
struct Block<'a> {
    kind: &'a str,
    /// What this declares, if it is a variable, a resource or an output.
    declares: Option<Name<'a>>,
    /// The name, if this is a module call.
    call: Option<&'a str>,
    /// The `source` of a module call, if that is a plain relative path.
    source: Option<&'a str>,
    /// Whether it has `count` or `for_each`.
    counted: bool,
    /// Where its body starts.
    start: usize,
}

/// The declarations and uses in `text`; `None` when they are not certain. Not
/// recursive: blocks may nest deeper than the stack.
///
/// The [`Cursor`] is the one of `structured::added_twice_terraform`, which also
/// records the uses.
fn scan(text: &str) -> Option<Scan<'_>> {
    let mut cursor = Cursor::new(text);
    let text = cursor.text;
    let mut decls = Vec::new();
    let mut calls = Vec::new();
    let mut open: Vec<Block<'_>> = Vec::new();
    loop {
        let closes = match cursor.next()? {
            Tok::Newline => false,
            Tok::End => break,
            Tok::Close(b'}') => true,
            Tok::Ident(name) => match cursor.next()? {
                Tok::Eq => {
                    let is_top = open.len() == 1;
                    let block = open.last_mut()?;
                    let start = cursor.at;
                    let first_ref = cursor.refs.len();
                    cursor.binds = name == "iterator";
                    cursor.may_fail = false;
                    cursor.certain =
                        block.kind != "required_providers" && !NOT_VALUES.contains(&name);
                    let closes = cursor.value()?;
                    if cursor.may_fail {
                        let refs = cursor.refs.iter_mut().skip(first_ref);
                        refs.for_each(|r| r.certain = false);
                    }
                    if is_top {
                        let value = text.get(start..cursor.at - usize::from(closes))?.trim();
                        match (block.kind, name) {
                            ("locals", _) => decls.push(Decl {
                                name: (Kind::Local, name),
                                body: value,
                                counted: false,
                            }),
                            // These may name what is gone.
                            ("moved" | "removed" | "import", "from" | "to") => {
                                cursor.refs.truncate(first_ref);
                            }
                            ("module", "source") => block.source = relative_path(value),
                            (_, "count" | "for_each") => block.counted = true,
                            _ => {}
                        }
                    }
                    closes
                }
                first => {
                    let labels = cursor.labels(first)?;
                    if name == "dynamic" {
                        cursor.bound.extend(&labels);
                    }
                    open.push(open_block(name, &labels, &open, cursor.at)?);
                    false
                }
            },
            _ => return None,
        };
        if !closes {
            continue;
        }
        let block = open.pop()?;
        let counted = block.counted;
        if let Some(name) = block.declares {
            decls.push(Decl {
                name,
                body: text.get(block.start..cursor.at - 1)?.trim(),
                counted,
            });
        }
        if let Some(name) = block.call {
            calls.push(Call {
                name,
                source: block.source,
                counted,
            });
        }
        match cursor.next()? {
            Tok::Newline => {}
            Tok::End => break,
            _ => return None,
        }
    }
    let Cursor {
        uses,
        mut refs,
        bound,
        ..
    } = cursor;
    for r in &mut refs {
        r.certain &= !bound.contains(r.name.0.first_word());
    }
    open.is_empty().then_some(Scan {
        text,
        decls,
        uses,
        refs,
        calls,
    })
}

/// The path in `value`, the text of an argument, if that is one plain string
/// that starts with `./` or `../`. A comment may follow it.
fn relative_path(value: &str) -> Option<&str> {
    let (path, rest) = value.strip_prefix('"')?.split_once('"')?;
    let rest = rest.trim_start();
    let is_alone = rest.is_empty() || ["#", "//", "/*"].iter().any(|c| rest.starts_with(c));
    let is_relative = path.starts_with("./") || path.starts_with("../");
    let is_plain = !path.contains(['$', '%', '\\']) && !path.contains("//");
    (is_alone && is_relative && is_plain).then_some(path)
}

/// The block `kind` with `labels` inside the `open` ones; `None` if it is
/// nested too deep, or hides or declares names in a way that is not clear.
fn open_block<'a>(
    kind: &'a str,
    labels: &[&'a str],
    open: &[Block],
    start: usize,
) -> Option<Block<'a>> {
    let is_unclear = |label: &&str| {
        label.contains(['$', '%', '\\']) || (kind == "dynamic" && Kind::of(label).is_some())
    };
    let in_locals = open.len() == 1 && open.iter().any(|b| b.kind == "locals");
    if open.len() >= MAX_DEPTH || in_locals || labels.iter().any(is_unclear) {
        return None;
    }
    let is_top = open.is_empty();
    let declares = match (kind, labels) {
        ("variable", [name]) if is_top => Some((Kind::Var, *name)),
        ("resource", [of, name]) if is_top => Some((Kind::Resource(of), *name)),
        ("output", [name]) if is_top => Some((Kind::Output, *name)),
        ("locals", []) => None,
        ("variable" | "locals", _) if is_top => return None,
        _ => None,
    };
    let call = match (kind, labels) {
        ("module", [name]) if is_top => Some(*name),
        _ => None,
    };
    Some(Block {
        kind,
        declares,
        call,
        source: None,
        counted: false,
        start,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tok<'a> {
    Ident(&'a str),
    /// The raw text between the quotes.
    Str(&'a str),
    Newline,
    /// A single `=`.
    Eq,
    /// `{`, `[` or `(`.
    Open(u8),
    /// `}`, `]` or `)`.
    Close(u8),
    Comma,
    Dot,
    /// A number, a heredoc or another operator.
    Other,
    /// The end of the file.
    End,
}

/// Reads tokens one by one. Every method that returns an `Option` returns
/// `None` when the text can't be read with certainty.
struct Cursor<'a> {
    text: &'a str,
    /// The next byte.
    at: usize,
    /// How many `${` and `%{` are open around it.
    depth: usize,
    /// Whether a use here certainly is one.
    certain: bool,
    /// Whether a name here is bound: after a `for`, or as an `iterator`.
    binds: bool,
    /// Whether the argument has a `try` or `can`, which may hide an error.
    may_fail: bool,
    /// The names that a `for`, a `dynamic` or an `iterator` binds.
    bound: HashSet<&'a str>,
    /// See [`Scan::uses`].
    uses: Vec<Use<'a>>,
    /// See [`Scan::refs`].
    refs: Vec<Use<'a>>,
}

impl<'a> Cursor<'a> {
    fn new(text: &'a str) -> Self {
        Cursor {
            text: text.strip_prefix('\u{feff}').unwrap_or(text),
            at: 0,
            depth: 0,
            certain: true,
            binds: false,
            may_fail: false,
            bound: HashSet::new(),
            uses: Vec::new(),
            refs: Vec::new(),
        }
    }

    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    /// Skip `s` if it is next; whether it was.
    fn eat(&mut self, s: &str) -> bool {
        let rest = self.text.as_bytes().get(self.at..).unwrap_or_default();
        let found = rest.starts_with(s.as_bytes());
        if found {
            self.at += s.len();
        }
        found
    }

    /// The next token, without the comments before it.
    fn next(&mut self) -> Option<Tok<'a>> {
        loop {
            let Some(b) = self.peek() else {
                return Some(Tok::End);
            };
            if self.eat("#") || self.eat("//") {
                let rest = self.text.get(self.at..)?;
                self.at += rest.find('\n').unwrap_or(rest.len());
                continue;
            }
            if self.eat("/*") {
                self.at += self.text.get(self.at..)?.find("*/")? + 2;
                continue;
            }
            if self.eat("\n") || self.eat("\r\n") {
                return Some(Tok::Newline);
            }
            if self.eat("<<") {
                self.heredoc()?;
                return Some(Tok::Other);
            }
            if ["==", "!=", "<=", ">=", "=>"].iter().any(|op| self.eat(op)) {
                return Some(Tok::Other);
            }
            if let Some(word) = self.word() {
                let is_number = word.starts_with(|c: char| c.is_numeric());
                return Some(if is_number {
                    Tok::Other
                } else {
                    Tok::Ident(word)
                });
            }
            self.at += 1;
            return Some(match b {
                b' ' | b'\t' => continue,
                b'"' => Tok::Str(self.string()?),
                b'=' => Tok::Eq,
                b',' => Tok::Comma,
                b'.' => Tok::Dot,
                b'{' | b'[' | b'(' => Tok::Open(b),
                b'}' | b']' | b')' => Tok::Close(b),
                b'+' | b'-' | b'*' | b'/' | b'%' | b'&' | b'|' | b'!' | b'<' | b'>' | b'?'
                | b':' | b'~' => Tok::Other,
                _ => return None,
            });
        }
    }

    /// Skip an identifier or a number (`n-a` is one name).
    fn word(&mut self) -> Option<&'a str> {
        let rest = self.text.get(self.at..)?;
        if rest.starts_with('-') {
            return None;
        }
        let end = rest.find(|c: char| !is_word_char(c)).unwrap_or(rest.len());
        self.at += end;
        rest.get(..end).filter(|word| !word.is_empty())
    }

    /// Skip the rest of a string whose first quote was just read; its text.
    fn string(&mut self) -> Option<&'a str> {
        let start = self.at;
        loop {
            let b = self.peek()?;
            match b {
                b'"' => {
                    let text = self.text.get(start..self.at)?;
                    self.at += 1;
                    return Some(text);
                }
                b'\n' => return None,
                b'\\' => {
                    self.at += 1;
                    if self.peek()? == b'\n' {
                        return None;
                    }
                    self.at += 1;
                }
                _ => self.template_byte(b)?,
            }
        }
    }

    /// Skip a heredoc whose `<<` was just read, up to the line break after its
    /// end marker. A use in it is not certain.
    fn heredoc(&mut self) -> Option<()> {
        self.eat("-");
        let marker = self
            .word()
            .filter(|word| !word.starts_with(|c: char| c.is_numeric()))?;
        if !(self.eat("\n") || self.eat("\r\n")) {
            return None;
        }
        let certain = std::mem::replace(&mut self.certain, false);
        loop {
            // At the start of a line.
            let rest = self.text.get(self.at..)?;
            let line = rest.get(..rest.find('\n')?)?;
            if line.trim() == marker {
                self.at += line.strip_suffix('\r').unwrap_or(line).len();
                self.certain = certain;
                return Some(());
            }
            loop {
                let b = self.peek()?;
                if b == b'\n' {
                    self.at += 1;
                    break;
                }
                self.template_byte(b)?;
            }
        }
    }

    /// Skip `b`, the next byte of a string or heredoc, with the whole `${...}`
    /// or `%{...}` that it may start.
    fn template_byte(&mut self, b: u8) -> Option<()> {
        self.at += 1;
        if !matches!(b, b'$' | b'%') {
            return Some(());
        }
        let mut run = 1;
        while self.peek() == Some(b) {
            self.at += 1;
            run += 1;
        }
        if self.peek() != Some(b'{') {
            return Some(());
        }
        self.at += 1;
        match run {
            1 => self.interpolation(),
            // `$${` is a literal `${`.
            2 => Some(()),
            _ => None,
        }
    }

    /// Read the rest of a `${` or `%{`, to its `}`.
    fn interpolation(&mut self) -> Option<()> {
        if self.depth >= MAX_DEPTH {
            return None;
        }
        self.depth += 1;
        let mut open = Vec::new();
        let mut last = Last::Other;
        loop {
            let tok = self.next()?;
            if tok == Tok::Newline {
                continue;
            }
            last = self.follow(last, tok)?;
            match tok {
                Tok::Open(b) => open.push(b),
                Tok::Close(b'}') if open.is_empty() => break,
                Tok::Close(b) => close(&mut open, b)?,
                Tok::End => return None,
                _ => {}
            }
        }
        self.depth -= 1;
        Some(())
    }

    /// Read the value of an argument and what ends it: a line break, or the
    /// `}` of the block. Whether it was the `}`.
    fn value(&mut self) -> Option<bool> {
        let mut open = Vec::new();
        let mut is_empty = true;
        let mut last = Last::Other;
        loop {
            let tok = self.next()?;
            if tok == Tok::Newline && !open.is_empty() {
                continue;
            }
            last = self.follow(last, tok)?;
            match tok {
                Tok::Open(b) => open.push(b),
                Tok::End => return None,
                Tok::Newline | Tok::Close(b'}') if open.is_empty() => {
                    return (!is_empty).then_some(tok != Tok::Newline);
                }
                Tok::Close(b) => close(&mut open, b)?,
                Tok::Eq | Tok::Comma if open.is_empty() => return None,
                _ => {}
            }
            is_empty = false;
        }
    }

    /// Record the use that `tok`, just read, completes after `last`. `None` for
    /// a `var` or `local` that is not the start of `var.name`.
    fn follow(&mut self, last: Last<'a>, tok: Tok<'a>) -> Option<Last<'a>> {
        if let Tok::Ident(word) = tok {
            if !last.is_dot() {
                self.note(word);
            }
        }
        Some(match (last, tok) {
            (Last::Root(kind, at), Tok::Dot) => Last::RootDot(kind, at),
            (Last::RootDot(kind, at), Tok::Ident(name)) => {
                let found = self.found((kind, name), at);
                self.uses.push(found);
                Last::Other
            }
            (Last::Root(..) | Last::RootDot(..), _) => return None,
            (Last::Word(word, at), Tok::Dot) => Last::WordDot(word, at),
            (Last::WordDot("module", at), Tok::Ident(call)) => Last::Call(call, at),
            (Last::WordDot(of, at), Tok::Ident(name)) => {
                let found = self.found((Kind::Resource(of), name), at);
                self.refs.push(found);
                Last::Resource
            }
            (Last::Resource, Tok::Dot) => Last::ResourceDot,
            (Last::ResourceDot, Tok::Ident(_)) => {
                self.refs.last_mut()?.member = true;
                Last::Other
            }
            (Last::Call(call, at), Tok::Dot) => Last::CallDot(call, at),
            (Last::CallDot(call, at), Tok::Ident(output)) => {
                let found = self.found((Kind::Module(call), output), at);
                self.refs.push(found);
                Last::Other
            }
            (_, Tok::Dot) => Last::Dot,
            (Last::Dot, _) => Last::Other,
            // After any other token, as line breaks in brackets are skipped.
            (_, Tok::Ident(word)) => {
                let at = self.at - word.len();
                match Kind::of(word) {
                    Some(kind) => Last::Root(kind, at),
                    None if NOT_TYPES.contains(&word) => Last::Other,
                    None => Last::Word(word, at),
                }
            }
            _ => Last::Other,
        })
    }

    fn found(&self, name: Name<'a>, at: usize) -> Use<'a> {
        Use {
            name,
            at,
            certain: self.certain,
            member: false,
        }
    }

    /// Note what `word`, which is not after a dot, says of the names around it.
    fn note(&mut self, word: &'a str) {
        match word {
            "for" => self.binds = true,
            "in" => self.binds = false,
            "try" | "can" => self.may_fail = true,
            _ if self.binds => {
                self.bound.insert(word);
            }
            _ => {}
        }
    }

    /// The labels of a block, of which `tok` is the first or its `{`, which is
    /// skipped.
    fn labels(&mut self, mut tok: Tok<'a>) -> Option<Vec<&'a str>> {
        let mut labels = Vec::new();
        loop {
            match tok {
                Tok::Str(label) | Tok::Ident(label) => labels.push(label),
                Tok::Open(b'{') => return Some(labels),
                _ => return None,
            }
            tok = self.next()?;
        }
    }
}

/// What the last token of an expression was, for [`Cursor::follow`]. A number
/// is the offset where the reference starts.
#[derive(Clone, Copy)]
enum Last<'a> {
    Other,
    /// A `.` that is none of the ones below.
    Dot,
    /// `var` or `local`.
    Root(Kind<'a>, usize),
    /// The `.` after it.
    RootDot(Kind<'a>, usize),
    /// Another word that may start a reference.
    Word(&'a str, usize),
    /// The `.` after it.
    WordDot(&'a str, usize),
    /// The name of a resource, the last one in [`Cursor::refs`].
    Resource,
    /// The `.` after it.
    ResourceDot,
    /// The name of a module call.
    Call(&'a str, usize),
    /// The `.` after it.
    CallDot(&'a str, usize),
}

impl Last<'_> {
    fn is_dot(self) -> bool {
        matches!(
            self,
            Last::Dot
                | Last::RootDot(..)
                | Last::WordDot(..)
                | Last::ResourceDot
                | Last::CallDot(..)
        )
    }
}

/// Whether `c` can be in an identifier or a number.
fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '-'
}

/// Close the innermost of the `open` brackets with `b`; `None` when it is of
/// another kind.
fn close(open: &mut Vec<u8>, b: u8) -> Option<()> {
    matches!((open.pop()?, b), (b'{', b'}') | (b'[', b']') | (b'(', b')')).then_some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Declarations as `var.x=body`, and uses as `var.x@line`, with a `?` when
    /// not certain.
    fn read(text: &str) -> Option<(Vec<String>, Vec<String>)> {
        let scan = scan(text)?;
        let show = |(kind, name): Name| format!("{}.{name}", kind.root());
        let decls = scan.decls.iter();
        let decls = decls.map(|d| format!("{}={}", show(d.name), d.body));
        let uses = scan.uses.iter().map(|u| {
            let line = 1 + scan.text[..u.at].matches('\n').count();
            let doubt = if u.certain { "" } else { "?" };
            format!("{}@{line}{doubt}", show(u.name))
        });
        Some((decls.collect(), uses.collect()))
    }

    #[test]
    fn declarations_and_uses() {
        let cases: &[(&str, &[&str], &[&str])] = &[
            ("", &[], &[]),
            ("\u{feff}variable \"a\" {}", &["var.a="], &[]),
            (
                "variable \"a\" {\r\n type = string\r\n}\r\n",
                &["var.a=type = string"],
                &[],
            ),
            ("variable a { type = string }", &["var.a=type = string"], &[]),
            (
                "locals {\n a = 1\n b-c = [\n 2\n ]\n}\n",
                &["local.a=1", "local.b-c=[\n 2\n ]"],
                &[],
            ),
            ("locals { a = 1 }", &["local.a=1"], &[]),
            // Only top-level blocks declare.
            ("t {\n variable \"a\" {}\n locals {\n b = 1\n }\n}\n", &[], &[]),
            // Uses.
            ("t {\n n = var.a-b\n}\n", &[], &["var.a-b@2"]),
            ("t { n = [var.a, local.a.b[0].c] }", &[], &["var.a@1", "local.a@1"]),
            ("t { n = f(\nvar\n.a...) }", &[], &["var.a@2"]),
            ("t { n = \"x${var.a}y%{ if local.b }z%{ endif }\" }", &[], &["var.a@1", "local.b@1"]),
            ("t { n = m[\"${f(\"${var.a}\")}\"] }", &[], &["var.a@1"]),
            ("t { n = <<-E\n var.a ${var.b} $${var.c}\n E\n m = var.d\n}", &[], &["var.b@2?", "var.d@4"]),
            ("t { n = \"${var\n.a}\" }", &[], &["var.a@1"]),
            // Not uses.
            ("t { n = [a.\nvar.b, \"${a.\nvar.b}\"] }", &[], &[]),
            ("t { n = module.var.a + x[0].local.b }", &[], &[]),
            ("t { n = \"var.a $${var.b} %%{var.c}\" }", &[], &[]),
            ("t {\n # var.a\n // var.a\n n = 1 /* var.a */\n}\n", &[], &[]),
            // Not certain.
            ("t { provider = local.a }", &[], &["local.a@1?"]),
            ("t { depends_on = [var.a] }", &[], &["var.a@1?"]),
            (
                "terraform {\n required_providers {\n local = { configuration_aliases = [local.a] }\n }\n}\n",
                &[],
                &["local.a@3?"],
            ),
        ];
        for (text, decls, uses) in cases {
            let (got_decls, got_uses) = read(text).unwrap_or_else(|| panic!("unread: {text:?}"));
            assert_eq!(got_decls, *decls, "{text:?}");
            assert_eq!(got_uses, *uses, "{text:?}");
        }
    }

    #[test]
    fn unclear_texts_are_not_read() {
        for text in [
            // `var` and `local` as names of their own.
            "t { n = [for var in xs : var.id] }",
            "t { n = \"%{ for local in xs }%{ endfor }\" }",
            "t { iterator = local }",
            "t { n = var }",
            "t { n = \"${var}\" }",
            "t { n = var[\"a\"] }",
            "t { n = var.0 }",
            "t { n = var.*.a }",
            "t {\n dynamic \"var\" {}\n}\n",
            // Declarations of another shape.
            "variable {}",
            "variable \"a\" \"b\" {}",
            "variable \"a$\" {}",
            "variable \"a\\n\" {}",
            "locals \"a\" {}",
            "locals {\n t {}\n}\n",
            // Not closed, or not HCL.
            "n = 1\n",
            "t {",
            "}",
            "t { n = (1] }",
            "t { n = \"a",
            "t { n = \"\\",
            "t { n = \"${a\" }",
            "t { n = \"$$${var.a}\" }",
            "/* x",
            "t {\n n = <<E\n}\n",
            "t {\n n = <<E\n${\nE\n}\n",
            "<<<<<<< ours\nt {}\n=======\n>>>>>>> theirs\n",
            "t {\n<<<<<<< ours\n n = 1\n=======\n n = 2\n>>>>>>> theirs\n}\n",
            "t { n = @ }",
            "t { n = é.\u{a0} }",
        ] {
            assert!(read(text).is_none(), "{text:?}");
        }
    }

    #[test]
    fn nesting_is_limited() {
        let blocks = |n: usize| format!("{}{}", "t {\n".repeat(n), "}\n".repeat(n));
        assert!(scan(&blocks(MAX_DEPTH)).is_some());
        assert!(scan(&blocks(MAX_DEPTH + 1)).is_none());
        let strings = |n: usize| {
            let (start, end) = ("\"${".repeat(n), "}\"".repeat(n));
            format!("t {{\n n = {start}var.a{end}\n}}\n")
        };
        assert!(scan(&strings(MAX_DEPTH)).is_some());
        assert!(scan(&strings(MAX_DEPTH + 1)).is_none());
        assert!(scan(&strings(100_000)).is_none());
    }

    /// Uses of resources and outputs as `a.b@line`, with a `?` when not certain
    /// and a `.` when an attribute follows.
    fn refs(text: &str) -> Vec<String> {
        let scan = scan(text).unwrap_or_else(|| panic!("unread: {text:?}"));
        let show = |r: &Use| {
            let line = 1 + scan.text[..r.at].matches('\n').count();
            let member = if r.member { "." } else { "" };
            let doubt = if r.certain { "" } else { "?" };
            format!("{}.{}{member}@{line}{doubt}", r.name.0.root(), r.name.1)
        };
        scan.refs.iter().map(show).collect()
    }

    #[test]
    fn uses_of_resources_and_outputs() {
        let cases: &[(&str, &[&str])] = &[
            ("t { n = a.b }", &["a.b@1"]),
            ("t { n = [a.b.c.d, a.b[0].c, a.b.*.c, a.b.0.c] }", &["a.b.@1", "a.b@1", "a.b@1", "a.b@1"]),
            ("t { n = \"${a.b.c}-${module.m.x}\" }", &["a.b.@1", "module.m.x@1"]),
            ("t { n = module.m.x.y.z }", &["module.m.x@1"]),
            ("t { n = [module.m, module.m[0].x, module.m[*].x] }", &[]),
            ("t { n = [x[0].a.b, f(1).a.b, 1.5] }", &[]),
            ("t { n = [data.a.b.c, each.value.x, path.module, self.id] }", &[]),
            ("t { n = f(x...) }", &[]),
            // Line breaks in brackets are skipped.
            ("t {\n n = {\n a = x.y\n b = z.w\n c = module.m.x\n d = u.v.w\n e = f\n g = i.j\n }\n}",
             &["x.y@3", "z.w@4", "module.m.x@5", "u.v.@6", "i.j@8"]),
            // Not certain.
            ("t {\n n = try(a.b, 1)\n m = c.d\n o = [can(1), e.f]\n}", &["a.b@2?", "c.d@3", "e.f@4?"]),
            ("t { depends_on = [a.b] }", &["a.b@1?"]),
            ("t { n = <<E\n${a.b}\nE\n}", &["a.b@2?"]),
            ("t {\n n = [for a, c in d.e : a.b + c.d]\n m = a.b\n}", &["d.e@2", "a.b@2?", "c.d@2?", "a.b@3?"]),
            ("t { n = \"%{ for a in d.e }${a.b}%{ endfor }\" }", &["d.e@1", "a.b@1?"]),
            ("t {\n dynamic \"a\" {\n iterator = c\n n = [a.b, c.d, e.f]\n }\n}", &["a.b@4?", "c.d@4?", "e.f@4"]),
            ("t { n = [for module in xs : module.m.x] }", &["module.m.x@1?"]),
            // The address of a state, not a use.
            ("moved {\n from = a.b\n to = a.c\n}\nremoved {\n from = a.b\n}\nimport {\n to = a.b\n id = c.d\n}", &["c.d@10"]),
            ("t {\n moved {\n from = a.b\n }\n}", &["a.b@3"]),
        ];
        for (text, want) in cases {
            assert_eq!(refs(text), *want, "{text:?}");
        }
        // A root on the line after such a use is still seen.
        let (_, uses) = read("t {\n n = {\n a = x.y\n b = var.z\n }\n}").unwrap();
        assert_eq!(uses, ["var.z@4"]);
    }

    #[test]
    fn declared_resources_and_outputs() {
        let text =
            "resource \"a\" \"b\" {\n count = 1\n}\nresource a c {\n t {\n count = 1\n }\n}\n\
            output \"o\" {\n value = 1\n}\nresource \"a\" {}\noutput {}\noutput \"p\" \"q\" {}\n\
            t {\n output \"r\" {}\n resource \"a\" \"d\" {}\n}\n";
        let scan = scan(text).unwrap();
        let decls = scan.decls.iter().map(|d| (d.name, d.counted));
        let want = [
            ((Kind::Resource("a"), "b"), true),
            ((Kind::Resource("a"), "c"), false),
            ((Kind::Output, "o"), false),
        ];
        assert_eq!(decls.collect::<Vec<_>>(), want);
    }

    #[test]
    fn module_calls() {
        for (body, source, counted) in [
            ("source = \"./n\"", Some("./n"), false),
            ("source = \"../n\" # x", Some("../n"), false),
            ("source = \"./n\"\n count = 1", Some("./n"), true),
            ("for_each = {}\n source = \"./n\"", Some("./n"), true),
            ("t {\n source = \"./n\"\n count = 1\n }", None, false),
            ("source = \"n\"", None, false),
            ("source = \"/n\"", None, false),
            ("source = \"./${path.module}\"", None, false),
            ("source = \"./n//m\"", None, false),
            ("source = (\"./n\")", None, false),
        ] {
            let text = format!("module \"m\" {{\n {body}\n}}\n");
            let scan = scan(&text).unwrap();
            let calls = scan.calls.iter().map(|c| (c.name, c.source, c.counted));
            assert_eq!(
                calls.collect::<Vec<_>>(),
                [("m", source, counted)],
                "{body}"
            );
        }
        for text in [
            "module {}",
            "module \"a\" \"b\" {}",
            "t {\n module \"a\" {}\n}",
        ] {
            assert!(scan(text).unwrap().calls.is_empty(), "{text}");
        }
    }

    #[test]
    fn paths_of_modules() {
        for (dir, source, want) in [
            ("", "./n", Some("n")),
            ("a/b", "../c/./d/", Some("a/c/d")),
            ("a", "../", Some("")),
            ("a", "../../n", None),
            ("", "../n", None),
        ] {
            assert_eq!(target(dir, source).as_deref(), want, "{dir} {source}");
        }
    }

    #[test]
    fn first_lines_and_dotted_words() {
        let text = "resource \"a\" \"b\" {}\n  resource \"a\"  \"c\"{\n# resource \"a\" \"d\"\n\
            resource a e {\nresources \"a\" \"f\" {\nresource \"a\" {\n";
        let want = [("a", "b"), ("a", "c"), ("a", "")];
        assert_eq!(headers(text, "resource").collect::<Vec<_>>(), want);
        let text = "x = f(a_b.c-d.e) + g . h";
        let want = [("a_b", "c-d"), ("c-d", "e"), ("", "")];
        assert_eq!(dotted(text).collect::<Vec<_>>(), want);
        assert_eq!(dotted("a").count(), 0);
    }

    #[test]
    fn no_resource_is_looked_for_without_both_changes() {
        let decl = "resource \"a\" \"b\" {}\n";
        let uses = "output \"o\" {\n value = a.b.id\n}\n";
        // Base, removing and adding version of a file with the declaration, and
        // of one with the use.
        let gate = |[b, r, a]: [&str; 3], [ub, ur, ua]: [&str; 3]| {
            let file = |base, ours, theirs| FileVersions {
                path: "a.tf",
                base,
                ours,
                theirs,
                merged: "",
            };
            let files = [file(b, r, a), file(ub, ur, ua)];
            let files: Vec<_> = files.iter().collect();
            may_break_resource(&files, MergeSide::Ours)
        };
        assert!(gate([decl, "", decl], ["", "", uses]));
        // Nothing went away.
        assert!(!gate([decl, decl, decl], ["", "", uses]));
        let more = format!("{decl}\n{decl}");
        assert!(!gate([decl, &more, decl], ["", "", uses]));
        // No use in a file that the other side changed.
        assert!(!gate([decl, "", decl], [uses, uses, uses]));
        assert!(!gate([decl, "", decl], ["", "", "x = a.c\n"]));
    }

    #[test]
    fn nothing_is_scanned_without_both_changes() {
        let decl = "variable \"a\" {}\n";
        let uses = "output \"o\" {\n value = var.a\n}\n";
        let file = |base, ours, theirs| FileVersions {
            path: "a.tf",
            base,
            ours,
            theirs,
            merged: "",
        };
        // One file each: base, removing side, adding side.
        let gate = |texts: &[[&'static str; 3]]| {
            let ours: Vec<_> = texts.iter().map(|[b, r, a]| file(b, r, a)).collect();
            let theirs: Vec<_> = texts.iter().map(|[b, r, a]| file(b, a, r)).collect();
            let ours = may_break(&ours.iter().collect::<Vec<_>>(), MergeSide::Ours);
            let theirs = may_break(&theirs.iter().collect::<Vec<_>>(), MergeSide::Theirs);
            assert_eq!(ours, theirs, "{texts:?}");
            ours
        };
        assert!(gate(&[[decl, "", decl], ["", "", uses]]));
        // No declaration in a file the remover changed.
        assert!(!gate(&[[decl, decl, decl], ["", "", uses]]));
        assert!(!gate(&[["", decl, ""], ["", "", uses]]));
        // No use in a file the other side changed.
        assert!(!gate(&[[decl, "", decl], [uses, uses, uses]]));
        assert!(!gate(&[[decl, "", decl], [uses, uses, ""]]));
    }
}
