//! Structured merges for well-known non-code files: package manifests and
//! lockfiles, `go.sum`, and changelogs.
//! Split version bumps in strict JSON and TOML defer to line merge.
//!
//! The benchmark (`yonk bench` over 24 popular repositories) found that most
//! textual conflicts are not in code at all: `package.json`,
//! `package-lock.json`, `History.md` / `CHANGES.rst` / `CHANGELOG.md`,
//! `uv.lock` and `go.sum` account for well over half of them. Each of these
//! files has a structure that makes most of those conflicts mechanical:
//!
//! - **JSON manifests and lockfiles** ([`json`]): a key-wise 3-way merge.
//!   Keys added, removed or changed on one side are taken; the same key
//!   changed to different values on both sides is a conflict, except for
//!   the version bumps listed below.
//! - **Other JSON config files** (`*.json`: `tsconfig.json`,
//!   `.eslintrc.json`, `composer.json`; [`json::merge_config`]): the same
//!   key-wise merge, at any depth, with no bump rule; an array changed on
//!   both sides merges as lines. Where git's line merge is clean, its result
//!   is used, with one exception: a result in which an object holds a key
//!   more often than the inputs explain (both sides added it, in different
//!   places) is kept as a whole-file conflict whose opening marker names the
//!   key, also where the key-level merge cannot read the file, since a
//!   parser would silently drop one side's value.
//!   A member that one side moved into another object and the other side
//!   deleted where it was is left to the line merge, in `package.json` too:
//!   by key it looks deleted on both sides, and the moved copy would stay.
//!   Files the strict JSON merge can't read, with `//` or `/* */` comments
//!   or trailing commas (JSONC, as `tsconfig.json` allows), go to the
//!   private `jsonc` module: the same rules on the shared `keyed` core,
//!   comments kept with the key after them.
//! - **Old duplicate keys in strict JSON** (all the JSON files above): a key
//!   that base already holds more than once does not stop the key-wise merge
//!   when both sides kept every copy, unchanged and in the same order. The
//!   copies are printed back as they are and the rest merges by key. A
//!   duplicate key a side added, removed, moved or edited is still
//!   [`Structured::Unsupported`] in [`json`]. The `jsonc` module accepts no
//!   duplicate keys in the objects it merges by key.
//! - **TOML config files** (any `*.toml` but the lockfiles:
//!   `pyproject.toml`, `Cargo.toml`, `ruff.toml`; [`toml::merge`]): tables
//!   and their keys merge key by key (the shared `keyed` core), keeping ours'
//!   layout; an array changed on both sides merges as lines, but elements
//!   both sides appended to a dependency array (`project.dependencies`
//!   and friends) are unioned. A key that one side moved by changing the
//!   header above it, and that the other side deleted or moved elsewhere, is a
//!   conflict (`toml_moved`, for the TOML lockfiles too). It never adds a conflict git's line merge
//!   would not have, except when it restores a deleted key, moves a key into
//!   another table, or produces invalid TOML. A key or table
//!   defined twice (both sides added it in different places) that neither
//!   side defines twice is a semantic break, kept as a whole-file conflict
//!   whose opening marker names the key, and counted in
//!   [`MergeReport::breaks`], also where the key-level merge cannot read
//!   the file.
//! - **`pnpm-lock.yaml`** ([`pnpm_lock`]): a key-wise merge of its YAML
//!   lines, atomic per resolved package and per importer dependency, with
//!   the same per-package and dangling-reference checks as `yarn.lock`.
//! - **`bun.lock`** ([`bun_lock`]): a key-wise merge of its lines, atomic per
//!   package, with the same per-reference checks.
//! - **`go.mod`** ([`go_mod`]): a 3-way merge of `require`, `replace`,
//!   `exclude` and `retract` entries keyed by module path, in our layout.
//!   The same module set to two different versions is a conflict.
//! - **`go.sum`**, **`go.work.sum`** ([`go_sum`]): a 3-way set merge of `module version hash`
//!   lines, written in Go's own order. The same module version with two
//!   different hashes is a conflict.
//! - **TOML lockfiles** ([`toml_lock`]: `Cargo.lock`, `uv.lock`,
//!   `poetry.lock`) and **`yarn.lock`** ([`yarn_lock`], v1 and berry): a
//!   3-way merge of keyed blocks (`[[package]]` by name, version and source;
//!   yarn entries by descriptor line), see the private `blocks` module.
//!   The same key with different content on the two sides is a conflict
//!   (except for the version bumps listed below), as is a merge that
//!   leaves a dependency pointing at a package that is gone or ambiguous.
//! - **`pom.xml`, `*.csproj`, `*.fsproj`, `*.vbproj` and
//!   `Directory.Packages.props`** ([`xml_deps`]): Maven `<dependencies>`
//!   and MSBuild `PackageReference` / `PackageVersion` item groups merge as
//!   sets keyed by coordinates (`groupId:artifactId`, `Include`); the rest of
//!   the file merges by lines. The same dependency at two versions is a conflict.
//! - **Changelogs** ([`changelog`]): where both sides only *added* entries at
//!   the same place, both sets of entries are kept (ours first), and
//!   sections are merged by heading. Anything else is left to the line merge.
//! - **Markdown** ([`markdown`]: `*.md`, `*.markdown`, `*.mdx`, except changelogs):
//!   sections split at ATX headings and matched by heading path, each merged
//!   with the line merge; sections added on both sides are kept, ours first.
//!   In `*.mdx`, more stays a conflict, because of its JSX and imports.
//!   What is still a conflict then goes to the private `markdown_links` module:
//!   on lines whose visible text no side changed, links one side added and URLs
//!   one side changed merge. Last comes the private `markdown_sentences` module:
//!   where the sides changed different sentences of a one-line paragraph, both stay.
//! - **Line sets** ([`line_set`]: `requirements*.txt`, `constraints*.txt`,
//!   `*.txt` and `*.in` in `requirements/` and `constraints/` directories
//!   (routed by [`ATTR_PATH_PATTERNS`]),
//!   `.gitignore`, `.dockerignore`, `.npmignore`): where both sides only
//!   added lines, both sets are kept next to the base line they followed.
//! - **Other `*.txt` files** ([`line_set`]): git's line merge, but where it
//!   conflicts and all three versions are the same kind of sorted list with
//!   no repeats, every kept and added line, sorted. Where that does not
//!   apply either, the private `headed_list` module merges lists under
//!   headings. Licenses, `CMakeLists.txt`, `robots.txt` and `llms.txt` have no
//!   [`Format`] and always take git's line merge.
//! - **`.pre-commit-config.yaml`** ([`precommit`]): `repos:` blocks merged
//!   by URL.
//! - **GitHub Actions workflows** ([`yaml::merge_gha`]:
//!   `.github/workflows/*.y{a,}ml`, routed by [`ATTR_PATH_PATTERNS`], and
//!   `action.y{a,}ml`): key by key ([`yaml`]), then line-merge conflicts
//!   that only bump the same `uses:` pins on both sides take the higher
//!   version ([`gha_pins`]).
//! - **Docker Compose files** ([`yaml::merge_config`]:
//!   `docker-compose.yml`, `compose.yaml` and their `.<variant>` forms):
//!   key by key, without the `uses:` pin rule. A key-level conflict is
//!   reported where git's line merge conflicts or would lose an edit.
//! - **Any other `*.yaml` or `*.yml`**: git's line merge, but a clean one
//!   that repeats a key in a mapping more often than base and both sides do
//!   (both added it in different places) is not kept: the key merge
//!   ([`yaml::merge`]) where it is clean (both added the same value), else a
//!   whole-file conflict whose opening marker names the key. Workflows and
//!   Compose files conflict on such a key too, and so does
//!   `.pre-commit-config.yaml` where its own merge can't read the file.
//!   Where git's line merge conflicts, the private `yaml_side_by_side` module
//!   is asked: it keeps entries both sides added side by side.
//! - **`.env`, `.env.*` and `*.properties`** (the private `dotenv` module):
//!   git's line merge, but a clean one that defines a key more often than
//!   base and both sides do is a whole-file conflict whose opening marker
//!   names the key. `yonk setup` routes only `.env.example` of these.
//! - **`*.proto`, `*.graphql` and `*.gql`, `*.tf`, `*.prisma`** (the private
//!   `added_twice_*` modules): git's line merge, but each module may refuse a
//!   clean one with a whole-file conflict, as for `.env`: where a block
//!   repeats a field, value or method name (`*.proto`), a field or enum value
//!   name (GraphQL) or an argument (`*.tf`) more often than base, ours and
//!   theirs each do. The `*.prisma` check refuses such a repeat of a field or
//!   value name, and also a name that ends up in the wrong block or is lost
//!   from its own. Where git's line merge of a `*.prisma` file conflicts, the
//!   private `prisma_fields` module is asked: it keeps both where the two
//!   sides only added lines, and those added at one place are the same lines
//!   or differently named fields of one `model` (ours first), unless the
//!   additions could clash elsewhere in the schema; otherwise git's conflict
//!   stays.
//!
//! Version bumped on both sides: Renovate, Dependabot and release branches
//! often move the same version to two different, higher values. These
//! drivers keep the higher one instead of a conflict, each only where its
//! own checks find nothing uncertain:
//!
//! - **`package.json`** ([`json::merge`]): a dependency under
//!   `dependencies`, `devDependencies`, `peerDependencies` or
//!   `optionalDependencies`, and the top-level `version`, by
//!   [`bump::pick_higher`] with [`bump::Scheme::Semver`]. One case goes
//!   beyond that rule: an exact pin (`1.0.3`, `=1.0.3`) on one side against
//!   a `^` or `~` range on the other compares the bare versions and keeps
//!   the winner as written. A dependency removed on one side and raised on
//!   the other stays removed (yonk-gs11: the human merge kept the removal
//!   in 124 of 124 such keys); any other change against a removal, or a
//!   dependency moved to another section, still conflicts.
//! - **`bun.lock`** ([`bun_lock::merge`]): only the project's own version
//!   (`workspaces[""].version`), as for `package-lock.json`.
//! - **`package-lock.json` and `npm-shrinkwrap.json`**
//!   ([`json::merge_lock`]): only the project's own version (top-level
//!   `version` and `packages[""].version`), the higher of two different
//!   valid semvers. Dependency entries changed on both sides still conflict.
//!   So does a dependency whose line one side kept while it changed the header
//!   above, so that it is now in another section or of another old package,
//!   and that the other side deleted.
//! - **`Cargo.lock`, `uv.lock` and `poetry.lock`** ([`toml_lock::merge`]):
//!   a registry package bumped on both sides takes the whole block of the
//!   side [`bump::pick_higher`] names (semver for `Cargo.lock`, PEP 440 for
//!   the others).
//! - **Requirements files** ([`line_set::merge`]): an `==` pin bumped on
//!   both sides, by PEP 440, with its `# via` lines.
//! - **`.pre-commit-config.yaml`** ([`precommit::merge`]): a `rev:` bumped
//!   on both sides, by [`bump::Scheme::Tag`].
//!
//! Everywhere else (`pnpm-lock.yaml`, `yarn.lock`, `go.mod`, `pom.xml`,
//! `*.csproj`), and wherever the rule cannot tell (a downgrade, a different
//! operator, a version it cannot parse), the same value changed on both
//! sides is a [`Structured::Conflict`].
//!
//! Git's clean text: where a structured merge is clean, git's line merge is
//! clean too and the texts differ, git's text is the result
//! ([`MergeReport::git_text_taken`]), as in [`crate::merge`]. Unless a check
//! finds it broken: a key, package or name repeated that no side repeats, a
//! TOML key in a table where neither side has it, a Docker Compose edit lost,
//! or a file that can't be read though every version can. Then the structured
//! text stands if the same check finds nothing in it, else the whole file
//! conflicts. One difference stays by the owner's decision: a comma after the
//! last member that makes a JSON file invalid is dropped, also where a side
//! wrote it. These formats keep their own rule, because a clean line merge is
//! known to be wrong for them:
//!
//! - **`go.sum`, `go.work.sum`**: a sorted set. Git keeps a line both sides
//!   added at different places twice, and two hashes of one module version side
//!   by side.
//! - **`package-lock.json`, `npm-shrinkwrap.json`**: many entries share the
//!   same lines (`"dev": true`, `}`), so git can line up two different packages
//!   and give one the other's lines.
//! - **`pnpm-lock.yaml`, `yarn.lock`, `bun.lock`**: git sees no references, so
//!   an entry one side removed can still be what the other side's new entry
//!   points at.
//! - **`Cargo.lock`, `uv.lock`, `poetry.lock`**: both of these, for
//!   `[[package]]` blocks; git also repeats a block that both sides added at
//!   different places.
//!
//! Lines counted: where a structured merge is clean and git's line merge
//! conflicts, each line of the result is counted ([`crate::merge`] does so for
//! code). If a line that a side deleted is back, or a line stands more or less
//! often than both sides' edits allow, git's conflict is the answer
//! ([`FallbackReason::LinesNotKept`]). The private `line_counts` module has the
//! exceptions: a comma at the end of a line, a `go.mod` directive with or without
//! parentheses, and lines such as `"license": "MIT"` in an npm lockfile.
//! Changelogs are not counted, as [`changelog`] says.
//!
//! Fallback is sacred: every format returns [`Structured::Unsupported`] on
//! anything it does not fully understand (a parse error, a layout it cannot
//! reproduce byte for byte, duplicate keys other than the old JSON ones
//! described above, an unknown line), and the caller then runs the ordinary
//! line merge. A structural conflict
//! ([`Structured::Conflict`]) is never turned into a clean merge: the caller
//! writes the line merge's conflicts, or one whole-file conflict when the line
//! merge would have been clean. In `package.json`, where the only clashes are
//! arrays that can't merge as lines, that is one conflict around each such
//! array instead, with the rest merged by key. For [`Format::JsonConfig`] and
//! [`Format::Toml`], a clean line merge is kept with a warning ([`MergeReport::config_clash`])
//! unless it introduces a duplicate JSON key or TOML definition, restores a
//! deleted TOML key, or moves a TOML key into another table. A YAML file's
//! clean line merge is refused when it leaves a key both sides added in it
//! twice, and so is that of a `.env` or `.properties` file.

// `.graphql`, `.prisma`, `.proto` and `.tf`: only a check, as for `.env`.
mod added_twice_graphql;
mod added_twice_prisma;
mod added_twice_proto;
mod added_twice_terraform;
mod blocks;
pub mod bump;
pub mod bun_lock;
pub mod changelog;
// `.env` and `.properties`: no merge of their own, only a check.
mod dotenv;
pub mod gha_pins;
pub mod go_mod;
pub mod go_sum;
// Lists under headings in `*.txt`.
mod headed_list;
pub mod json;
// JSONC config files (comments, trailing commas), on the keyed core.
mod jsonc;
// The shared key-level merge core of the TOML (and, next, YAML:
// yonk-slg.59) config merges.
mod keyed;
// The count of every line in a clean merge where git conflicts.
mod line_counts;
pub mod line_set;
pub mod markdown;
mod markdown_links;
mod markdown_sentences;
pub mod pnpm_lock;
pub mod precommit;
// Fields both sides added to a `*.prisma` model.
mod prisma_fields;
pub mod toml;
pub mod toml_lock;
mod toml_moved;
pub mod xml_deps;
pub mod yaml;
// Entries both sides added side by side in plain YAML.
mod yaml_side_by_side;
pub mod yarn_lock;

use crate::line;
use crate::merge::git_text::whole_lines;
use crate::merge::{FallbackReason, MergeOptions, MergeOutcome, MergeReport, MergeStrategy};
use std::path::Path;

/// `.gitattributes` patterns for the files [`format_for`] recognises by
/// name, so `yonk setup` routes them to the merge driver. `.env.example` is
/// here without a [`Format`]: it is line-merged and only checked. Changelogs
/// are routed by the globs in [`changelog::ATTR_PATTERNS`] (`CHANGELOG*`,
/// ...), which cover every name a list here could hold.
pub const ATTR_PATTERNS: &[&str] = &[
    "package.json",
    "package-lock.json",
    "npm-shrinkwrap.json",
    "pnpm-lock.yaml",
    "go.sum",
    "go.mod",
    "Cargo.lock",
    "uv.lock",
    "poetry.lock",
    "yarn.lock",
    "bun.lock",
    "pom.xml",
    "*.csproj",
    "*.fsproj",
    "*.vbproj",
    "Directory.Packages.props",
    "*.md",
    "*.markdown",
    "requirements*.txt",
    "constraints*.txt",
    ".gitignore",
    ".dockerignore",
    ".npmignore",
    "action.yml",
    "action.yaml",
    ".pre-commit-config.yaml",
    "docker-compose.yml",
    "docker-compose.yaml",
    "docker-compose.*.yml",
    "docker-compose.*.yaml",
    "compose.yml",
    "compose.yaml",
    "compose.*.yml",
    "compose.*.yaml",
    "*.json",
    "*.toml",
    "*.txt",
    "*.prisma",
    ".env.example",
    "*.yml",
    "*.yaml",
    "*.mdx",
    "go.work.sum",
];

/// `.gitattributes` patterns for the files [`format_for`] recognises by
/// their directory rather than their name: `*.txt` and `*.in` files in a
/// `requirements/` or `constraints/` directory (see
/// [`line_set::flavor_for_path`]) and GitHub Actions workflows directly in
/// `.github/workflows/` (see [`gha_pins::is_gha_path`]). Unlike
/// [`ATTR_PATTERNS`] they hold a slash, so git matches them against the
/// whole path; the leading `**/` makes them match at any depth, the root
/// included. Each has the form `**/<dir>/*<suffix>`, where `<dir>` may span
/// several components (`.github/workflows`) and `<suffix>` holds no glob
/// character.
pub const ATTR_PATH_PATTERNS: &[&str] = &[
    "**/requirements/*.txt",
    "**/requirements/*.in",
    "**/constraints/*.txt",
    "**/constraints/*.in",
    "**/.github/workflows/*.yml",
    "**/.github/workflows/*.yaml",
];

/// A file format with a structured merge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// `package.json`.
    Json,
    /// `package-lock.json`, `npm-shrinkwrap.json`: [`Format::Json`], except
    /// for the project's own version (see [`json::merge_lock`]).
    NpmLock,
    /// Any other `*.json` (`tsconfig.json`, `.eslintrc.json`,
    /// `composer.json`), except `*.lock.json` lockfiles: see
    /// [`json::merge_config`].
    JsonConfig,
    /// `pnpm-lock.yaml`.
    PnpmLock,
    /// `go.sum` and `go.work.sum`.
    GoSum,
    /// `go.mod`.
    GoMod,
    /// `CHANGELOG.md`, `CHANGES.rst`, `History.md`, `NEWS`, ...
    Changelog,
    /// `Cargo.lock`, `uv.lock`, `poetry.lock`.
    TomlLock(toml_lock::Flavor),
    /// Any other `*.toml` (`pyproject.toml`, `Cargo.toml`, `ruff.toml`):
    /// see [`toml::merge`].
    Toml,
    /// `yarn.lock` (v1 and berry).
    YarnLock,
    /// `bun.lock`, Bun's text lockfile.
    BunLock,
    /// `*.md`, `*.markdown`, `*.mdx` (not changelogs). [`merge`] reads them
    /// all as Markdown; a file merge has the path, and uses
    /// [`markdown::merge_mdx_with`] for `*.mdx`.
    Markdown,
    /// `requirements*.txt`, `constraints*.txt`, `.gitignore`, ...
    LineSet(line_set::Flavor),
    /// `pom.xml`, .NET project files and `Directory.Packages.props`: their
    /// dependency lists.
    XmlDeps,
    /// GitHub Actions workflows and `action.yml` (their keys, then their
    /// `uses:` pins): see [`yaml::merge_gha`].
    GhaPins,
    /// YAML config that is not a workflow: Docker Compose files
    /// (`docker-compose.yml`, `compose.yaml`, `compose.prod.yaml`), key by
    /// key without the `uses:` pin rule: see [`yaml::merge_config`].
    YamlConfig,
    /// `.pre-commit-config.yaml`: its `repos:` blocks, keyed by URL.
    PreCommit,
    /// Any other `*.txt`, except names known to hold something else
    /// (`LICENSE.txt`, `CMakeLists.txt`): lists under headings.
    HeadedList,
    /// `*.prisma`: fields both sides added.
    PrismaFields,
    /// Any other `*.yml` or `*.yaml`: entries both sides added side by side.
    YamlSideBySide,
}

impl Format {
    /// Whether git's line merge, with the checks and the sorted-list merge a
    /// file of this kind had before it had a format, decides first, and
    /// [`merge_with`] is asked only where that leaves git's conflict.
    fn after_line_merge(self) -> bool {
        matches!(
            self,
            Format::HeadedList | Format::PrismaFields | Format::YamlSideBySide
        )
    }

    /// Whether reports should treat the file as one without a structured
    /// merge: its format's module is asked only where git's line merge, and
    /// the checks a file of its kind gets, leave a conflict.
    pub fn line_only(self) -> bool {
        matches!(
            self,
            Format::HeadedList | Format::PrismaFields | Format::YamlSideBySide
        )
    }
}

/// The outcome of a structured merge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Structured {
    /// Merged cleanly.
    Clean(String),
    /// The structure shows a real conflict (the same key changed to different
    /// values, or changed on one side and removed on the other). It carries
    /// the clashing key when the format can name it (see
    /// [`Structured::clash_key`]).
    Conflict(Option<String>),
    /// The input is outside what this merge understands: use the line merge.
    Unsupported,
}

/// Longest clashing key a [`Structured::Conflict`] carries, in characters.
pub const MAX_CLASH_KEY_CHARS: usize = 80;

impl Structured {
    /// A conflict on `key`, cut to [`MAX_CLASH_KEY_CHARS`] characters.
    pub fn conflict_on(key: &str) -> Structured {
        Structured::Conflict(Some(key.chars().take(MAX_CLASH_KEY_CHARS).collect()))
    }

    /// A conflict whose key the format cannot name.
    pub const fn unnamed_conflict() -> Structured {
        Structured::Conflict(None)
    }

    /// Whether this is a [`Structured::Conflict`].
    pub fn is_conflict(&self) -> bool {
        matches!(self, Structured::Conflict(_))
    }

    /// The first key both sides changed differently, as the merge met it:
    /// a dotted JSON key path (`dependencies.typescript`, `(root)` for the
    /// document itself), `package.<name>` in TOML lockfiles (or the table
    /// name, `metadata`), the package in `yarn.lock`, `module@version` in
    /// `go.sum`, the module (or directive) in `go.mod`, the nearest heading
    /// in Markdown (`(top)` above the first one). `None` when this is not
    /// a conflict or the format does not name it.
    pub fn clash_key(&self) -> Option<&str> {
        match self {
            Structured::Conflict(key) => key.as_deref(),
            _ => None,
        }
    }
}

/// The structured format for a path, from its file name alone.
pub fn format_for(path: &Path) -> Option<Format> {
    let name = path.file_name()?.to_str()?;
    if gha_pins::is_gha_path(path) {
        return Some(Format::GhaPins);
    }
    if yaml::is_compose_name(name) {
        return Some(Format::YamlConfig);
    }
    match name {
        "package.json" => Some(Format::Json),
        "package-lock.json" | "npm-shrinkwrap.json" => Some(Format::NpmLock),
        "pnpm-lock.yaml" => Some(Format::PnpmLock),
        "go.sum" | "go.work.sum" => Some(Format::GoSum),
        "go.mod" => Some(Format::GoMod),
        "Cargo.lock" => Some(Format::TomlLock(toml_lock::Flavor::Cargo)),
        "uv.lock" => Some(Format::TomlLock(toml_lock::Flavor::Uv)),
        "poetry.lock" => Some(Format::TomlLock(toml_lock::Flavor::Poetry)),
        "yarn.lock" => Some(Format::YarnLock),
        "bun.lock" => Some(Format::BunLock),
        "pom.xml" => Some(Format::XmlDeps),
        ".pre-commit-config.yaml" => Some(Format::PreCommit),
        "Directory.Packages.props" => Some(Format::XmlDeps),
        _ if [".csproj", ".fsproj", ".vbproj"]
            .iter()
            .any(|ext| name.len() > ext.len() && name.ends_with(ext)) =>
        {
            Some(Format::XmlDeps)
        }
        // `packages.lock.json` (NuGet) and friends are lockfiles, not config.
        _ if name.len() > 5 && name.ends_with(".json") && !name.ends_with(".lock.json") => {
            Some(Format::JsonConfig)
        }
        _ if name.len() > 5 && name.ends_with(".toml") => Some(Format::Toml),
        _ => line_set::flavor_for_path(path)
            .map(Format::LineSet)
            .or_else(|| changelog::is_changelog_name(name).then_some(Format::Changelog))
            .or_else(|| markdown::is_markdown_name(name).then_some(Format::Markdown))
            .or_else(|| line_set::is_text_list_path(path).then_some(Format::HeadedList))
            .or_else(|| {
                (NamedFile::for_path(path) == Some(NamedFile::Prisma))
                    .then_some(Format::PrismaFields)
            })
            .or_else(|| {
                (is_yaml_name(path) && crate::Language::from_path(path).is_none())
                    .then_some(Format::YamlSideBySide)
            }),
    }
}

/// Merge three versions of a file in `format`, with the default line diff
/// (Myers) where a format falls back on lines (changelogs).
pub fn merge(format: Format, base: &str, ours: &str, theirs: &str) -> Structured {
    merge_with(format, base, ours, theirs, line::DiffAlgorithm::default())
}

/// [`merge`] with the caller's line diff, for the formats that line up all or
/// part of the versions by lines (changelogs, Markdown, XML dependencies,
/// YAML config, arrays in `package.json` and JSON config); the others ignore
/// it.
pub fn merge_with(
    format: Format,
    base: &str,
    ours: &str,
    theirs: &str,
    diff_algorithm: line::DiffAlgorithm,
) -> Structured {
    let result = match format {
        Format::Json => json::merge_with(base, ours, theirs, diff_algorithm),
        Format::NpmLock => json::merge_lock(base, ours, theirs),
        Format::JsonConfig => match json::merge_config_with(base, ours, theirs, diff_algorithm) {
            // Comments or trailing commas (`tsconfig.json`): the JSONC merge.
            Structured::Unsupported => jsonc::merge(base, ours, theirs),
            r => r,
        },
        Format::PnpmLock => pnpm_lock::merge(base, ours, theirs),
        Format::GoSum => go_sum::merge(base, ours, theirs),
        Format::GoMod => go_mod::merge(base, ours, theirs),
        Format::Changelog => changelog::merge_with(base, ours, theirs, diff_algorithm),
        Format::TomlLock(flavor) => toml_lock::merge(flavor, base, ours, theirs),
        Format::Toml => toml::merge(base, ours, theirs),
        Format::YarnLock => yarn_lock::merge(base, ours, theirs),
        Format::BunLock => bun_lock::merge(base, ours, theirs),
        Format::Markdown => {
            let result = markdown::merge_with(base, ours, theirs, diff_algorithm);
            or_links(result, base, ours, theirs, diff_algorithm)
        }
        Format::LineSet(flavor) => line_set::merge(flavor, base, ours, theirs),
        Format::XmlDeps => xml_deps::merge_with(base, ours, theirs, diff_algorithm),
        Format::GhaPins => yaml::merge_gha(base, ours, theirs, diff_algorithm),
        Format::YamlConfig => yaml::merge_config(base, ours, theirs, diff_algorithm),
        Format::PreCommit => precommit::merge(base, ours, theirs),
        Format::HeadedList => headed_list::merge(base, ours, theirs),
        Format::PrismaFields => prisma_fields::merge(base, ours, theirs),
        Format::YamlSideBySide => yaml_side_by_side::merge(base, ours, theirs),
    };
    // Check after the JSONC fallback so it cannot undo this decision.
    if matches!(result, Structured::Clean(_))
        && match format {
            Format::Json | Format::JsonConfig => {
                json::version_parts_split(base, ours, theirs)
                    || jsonc::moved_and_deleted(
                        base,
                        ours,
                        theirs,
                        format == Format::Json,
                        diff_algorithm,
                    )
            }
            Format::NpmLock => json::version_parts_split(base, ours, theirs),
            Format::Toml => toml::version_parts_split(base, ours, theirs),
            _ => false,
        }
    {
        return Structured::Unsupported;
    }
    // A conflict, not git's line merge, which is no judge of a lockfile.
    if format == Format::NpmLock
        && matches!(result, Structured::Clean(_))
        && jsonc::lock_kept_and_deleted(base, ours, theirs, diff_algorithm)
    {
        return Structured::unnamed_conflict();
    }
    result
}

/// The Markdown merge's `result`, or where that is not clean, the merge of lines
/// on which only links changed or, failing that, of lines on which the sides
/// changed different sentences, if there is one.
fn or_links(
    result: Structured,
    base: &str,
    ours: &str,
    theirs: &str,
    diff_algorithm: line::DiffAlgorithm,
) -> Structured {
    if matches!(result, Structured::Clean(_)) {
        return result;
    }
    markdown_links::merge(base, ours, theirs, diff_algorithm)
        .or_else(|| markdown_sentences::merge(base, ours, theirs, diff_algorithm))
        .map_or(result, Structured::Clean)
}

/// [`merge_with`] under `policy`, with the bumps it resolved by taking the
/// higher version (always none under [`bump::BumpPolicy::Conflict`], and
/// none unless the result is [`Structured::Clean`]).
pub fn merge_with_policy(
    format: Format,
    base: &str,
    ours: &str,
    theirs: &str,
    diff_algorithm: line::DiffAlgorithm,
    policy: bump::BumpPolicy,
) -> (Structured, Vec<bump::ResolvedBump>) {
    let (structured, mut resolved) = with_bump_policy(policy, || {
        merge_with(format, base, ours, theirs, diff_algorithm)
    });
    if !matches!(structured, Structured::Clean(_)) {
        resolved.clear();
    }
    (structured, resolved)
}

/// Run `f` (typically a whole file merge, such as
/// [`crate::merge::merge_files_traced`]) with `policy` deciding what every
/// structured merge on this thread does with a value bumped on both sides,
/// and return the bumps the clean structured merges inside it resolved by
/// taking the higher version, in the order they were met.
///
/// The policy and the list are per thread and restored when `f` returns or
/// unwinds, so scopes nest and parallel merges don't see each other's.
pub fn with_bump_policy<R>(
    policy: bump::BumpPolicy,
    f: impl FnOnce() -> R,
) -> (R, Vec<bump::ResolvedBump>) {
    /// Puts the outer scope back, also on unwind.
    struct Restore(Option<bump::Scope>);
    impl Drop for Restore {
        fn drop(&mut self) {
            if let Some(outer) = self.0.take() {
                bump::SCOPE.with(|s| *s.borrow_mut() = outer);
            }
        }
    }
    let outer = bump::SCOPE.with(|s| {
        std::mem::replace(
            &mut *s.borrow_mut(),
            bump::Scope {
                policy,
                resolved: Some(Vec::new()),
            },
        )
    });
    let restore = Restore(Some(outer));
    let r = f();
    let resolved = bump::SCOPE.with(|s| s.borrow_mut().resolved.take().unwrap_or_default());
    drop(restore);
    (r, resolved)
}

/// The structured merge for `path`, as [`crate::merge::merge_files_report`]
/// reports it; `None` when the path has no structured format, a version is
/// over 8 times [`MergeOptions::max_file_bytes`] (lockfiles are big but
/// parse in linear time), or the format can't handle the input: then the
/// caller goes on with its usual path (the line merge).
///
/// A clean structured merge is reported as [`MergeStrategy::Entity`] with no
/// entity counts. A structural conflict is written as the line merge's
/// conflicts, or as one whole-file conflict when the line merge is clean
/// (in `package.json`, as one conflict around each array that can't merge as
/// lines, when nothing else clashes and no version bump was resolved).
/// The exceptions, JSON config and TOML files, keep git's line merge where
/// it is clean, and report it as the caller's line fallback would (the line
/// merge already ran here, so it is not run again), with the clashing key
/// in [`MergeReport::config_clash`]. Invalid TOML, a JSON object that
/// repeats a key more often than the inputs explain, and clean line merges
/// that move a TOML key into another table are refused. A structural conflict
/// also prevents a clean line merge from restoring a deleted TOML key.
/// A [`Format::HeadedList`] file is line-merged here too, and where that
/// conflicts may merge as a sorted list (`text_list_report`).
/// [`Format::YamlSideBySide`], `.env` and `.properties` files, and the files
/// of [`NamedFile`] are line-merged here too, to refuse a clean result that
/// holds a key twice (`plain_yaml_report`, `checked_line_report`). Only where
/// the result is still git's conflict is the format's own module asked.
pub(crate) fn merge_report(
    path: &Path,
    base: &str,
    ours: &str,
    theirs: &str,
    opts: &MergeOptions,
) -> Option<MergeReport> {
    let bumps = resolved_bumps();
    let r = git_text_report(path, base, ours, theirs, opts)?;
    let r = refuse_line_counts(path, [base, ours, theirs], opts, r);
    if matches!(r.outcome, MergeOutcome::Conflict { .. }) {
        forget_bumps(bumps);
    }
    Some(r)
}

/// [`merge_report`], before the lines of a clean result are counted.
fn git_text_report(
    path: &Path,
    base: &str,
    ours: &str,
    theirs: &str,
    opts: &MergeOptions,
) -> Option<MergeReport> {
    let bumps = resolved_bumps();
    let r = structured_report(path, base, ours, theirs, opts)?;
    let own = matches!(r.strategy, MergeStrategy::Entity);
    let (MergeOutcome::Clean(text), true, false) = (&r.outcome, own, keeps_own_rule(path)) else {
        return Some(r);
    };
    // Git's clean text wins over another clean text.
    let lm = whole_lines(base, ours, theirs, &opts.line);
    let line_conflicts = Some(lm.conflicts);
    let git = git_texts(lm, base, ours, theirs, &opts.line);
    let sides = [base, ours, theirs];
    let git = match git.first() {
        Some(first) if !git.contains(text) => first,
        _ => {
            return Some(MergeReport {
                line_conflicts,
                ..r
            })
        }
    };
    let json = matches!(format_for(path), Some(Format::Json | Format::JsonConfig));
    if json && json::only_drops_commas(git, text) {
        return Some(MergeReport {
            line_conflicts,
            ..r
        });
    }
    let wrong = |text: &str| git_text_wrong(path, sides, text);
    if wrong(git) && !wrong(text) {
        return Some(MergeReport {
            line_conflicts,
            ..r
        });
    }
    // Yonk's own text, with the bumps it resolved, is not the result.
    forget_bumps(bumps);
    if wrong(git) {
        let labels = line::Labels::default();
        return Some(MergeReport {
            outcome: MergeOutcome::Conflict {
                merged: whole_file_conflict(base, ours, theirs, &labels, &opts.line),
                conflicts: 1,
            },
            line_conflicts,
            refused_clean: true,
            ..r
        });
    }
    Some(MergeReport {
        outcome: MergeOutcome::Clean(git.clone()),
        strategy: MergeStrategy::GitIdentical,
        line_conflicts,
        git_text_taken: true,
        ..r
    })
}

/// The clean texts git gives: the line merge `lm` that ran with `opts`, and
/// for a caller with another line diff than `git merge`'s, the histogram one.
fn git_texts(
    lm: line::LineMerge,
    base: &str,
    ours: &str,
    theirs: &str,
    opts: &line::MergeOptions,
) -> Vec<String> {
    let mut texts = Vec::new();
    if lm.is_clean() {
        texts.push(lm.text);
    }
    if opts.diff_algorithm != line::DiffAlgorithm::Histogram {
        let histogram = line::MergeOptions {
            diff_algorithm: line::DiffAlgorithm::Histogram,
            ..*opts
        };
        let h = whole_lines(base, ours, theirs, &histogram);
        if h.is_clean() {
            texts.push(h.text);
        }
    }
    texts
}

/// Whether git's clean text is not asked for a file of this format, since a
/// line merge is known to be wrong for it (see the module docs, "Git's clean
/// text").
fn keeps_own_rule(path: &Path) -> bool {
    matches!(
        format_for(path),
        Some(
            Format::NpmLock
                | Format::PnpmLock
                | Format::GoSum
                | Format::TomlLock(_)
                | Format::YarnLock
                | Format::BunLock
        )
    )
}

/// Whether a check finds `text`, a clean merge of `sides` (base, ours and
/// theirs), broken for its format: it repeats a key, a package or a name that
/// no side repeats, puts a TOML key where neither side has it, loses a Docker
/// Compose edit, or can't be read although every side can (a JSON file with
/// the comma after its last member left in, say).
fn git_text_wrong(path: &Path, sides: [&str; 3], text: &str) -> bool {
    let [base, ours, theirs] = sides;
    // Every version reads as a file of the format, but the merge does not:
    // each of these merges refuses a file it can't read or that has a key
    // twice, also when all three versions are the same.
    let unread = |merge: fn(&str, &str, &str) -> Structured| {
        let reads = |v: &str| matches!(merge(v, v, v), Structured::Clean(_));
        sides.iter().all(|v| reads(v)) && !reads(text)
    };
    match format_for(path) {
        Some(Format::Json | Format::JsonConfig) => {
            jsonc::introduced_repeat(base, ours, theirs, text).is_some()
                || !json::reads_like(sides, text)
        }
        Some(Format::Toml) => {
            toml::introduced_clash(ours, theirs, text).is_some()
                || toml::relocated_key(ours, theirs, text).is_some()
                || toml::restored_deletion(base, ours, theirs, text).is_some()
        }
        Some(Format::GoMod) => unread(go_mod::merge),
        Some(Format::XmlDeps) => unread(xml_deps::merge),
        Some(Format::PreCommit) => {
            unread(precommit::merge) || yaml::added_twice(sides, text).is_some()
        }
        Some(Format::GhaPins | Format::YamlSideBySide) => yaml::added_twice(sides, text).is_some(),
        Some(Format::YamlConfig) => {
            yaml::added_twice(sides, text).is_some()
                || !yaml::compose_fallback_ok(base, ours, theirs, text)
        }
        Some(Format::LineSet(line_set::Flavor::Requirements)) => {
            line_set::required_twice(sides, text)
        }
        Some(Format::PrismaFields) => added_twice_prisma::added_twice(sides, text).is_some(),
        // An ignore file may repeat a pattern, and these are asked only where
        // git's line merge conflicts.
        Some(
            Format::LineSet(line_set::Flavor::Ignore)
            | Format::Changelog
            | Format::Markdown
            | Format::HeadedList,
        ) => false,
        // These keep their own rule (`keeps_own_rule`).
        Some(
            Format::NpmLock
            | Format::PnpmLock
            | Format::GoSum
            | Format::TomlLock(_)
            | Format::YarnLock
            | Format::BunLock,
        )
        | None => false,
    }
}

/// How many resolved bumps the caller's scope holds.
fn resolved_bumps() -> usize {
    bump::SCOPE.with(|s| s.borrow().resolved.as_ref().map_or(0, Vec::len))
}

/// Drop the bumps recorded after the first `keep`.
fn forget_bumps(keep: usize) {
    bump::SCOPE.with(|s| {
        if let Some(v) = s.borrow_mut().resolved.as_mut() {
            v.truncate(keep);
        }
    });
}

/// `r`, or git's line merge where that conflicts and the clean text of `r` has a
/// line more or less often than the versions allow ([`line_counts`]).
fn refuse_line_counts(
    path: &Path,
    sides: [&str; 3],
    opts: &MergeOptions,
    r: MergeReport,
) -> MergeReport {
    let (MergeOutcome::Clean(text), MergeStrategy::Entity) = (&r.outcome, r.strategy) else {
        return r;
    };
    let Some(format) = format_for(path) else {
        return r;
    };
    if line_counts::kept(format, sides, text) {
        return r;
    }
    let [base, ours, theirs] = sides;
    let lm = whole_lines(base, ours, theirs, &opts.line);
    let (merged, conflicts) = (lm.text.clone(), lm.conflicts);
    if !git_texts(lm, base, ours, theirs, &opts.line).is_empty() {
        return r;
    }
    MergeReport {
        outcome: MergeOutcome::Conflict { merged, conflicts },
        strategy: MergeStrategy::Line(FallbackReason::LinesNotKept),
        line_conflicts: Some(conflicts),
        ..r
    }
}

/// [`merge_report`], before git's clean text is compared with a clean result.
fn structured_report(
    path: &Path,
    base: &str,
    ours: &str,
    theirs: &str,
    opts: &MergeOptions,
) -> Option<MergeReport> {
    let format = format_for(path);
    let limit = opts.max_file_bytes.saturating_mul(8);
    if [base, ours, theirs].iter().any(|s| s.len() > limit) {
        return None;
    }
    let Some(format) = format else {
        return formatless_report(path, base, ours, theirs, opts);
    };
    if format.after_line_merge() {
        return after_line_report(format, path, base, ours, theirs, opts);
    }
    let structured = if format == Format::Markdown && markdown::is_mdx_path(path) {
        let diff_algorithm = opts.line.diff_algorithm;
        let result = markdown::merge_mdx_with(base, ours, theirs, diff_algorithm);
        or_links(result, base, ours, theirs, diff_algorithm)
    } else {
        merge_in_scope(format, base, ours, theirs, opts)
    };
    let mut labels = line::Labels::default();
    // Git's clean line merge of a TOML config file that defines a key or
    // table twice is not TOML at all: a semantic break, kept as a conflict
    // (yonk-4gpt) whose opening marker names the key (yonk-aq7s).
    let toml_break = |lm: &line::LineMerge| {
        if format == Format::Toml && lm.is_clean() {
            toml::introduced_clash(ours, theirs, &lm.text)
        } else {
            None
        }
    };
    let toml_moved = |lm: &line::LineMerge| {
        if format == Format::Toml && lm.is_clean() {
            toml::relocated_key(ours, theirs, &lm.text)
        } else {
            None
        }
    };
    // Git's clean line merge of a JSON config file that repeats a key: still
    // JSON, but every parser drops one side's value (yonk-b5aq3).
    let json_repeat = |lm: &line::LineMerge| {
        if format == Format::JsonConfig && lm.is_clean() {
            jsonc::introduced_repeat(base, ours, theirs, &lm.text)
        } else {
            None
        }
    };
    let mut refused_clean = false;
    let mut breaks = 0;
    let mut config_break = None;
    let (outcome, line_conflicts) = match structured {
        Structured::Unsupported if matches!(format, Format::JsonConfig | Format::Toml) => {
            let lm = whole_lines(base, ours, theirs, &opts.line);
            if let Some(key) = toml_break(&lm) {
                breaks = 1;
                config_break = Some(key.clone());
                labels.ours = toml_break_label(&labels.ours, &key);
            } else if let Some(key) = toml_moved(&lm) {
                refused_clean = true;
                labels.ours = toml_moved_label(&labels.ours, &key);
            } else if let Some(key) = json_repeat(&lm) {
                refused_clean = true;
                labels.ours = json_repeat_label(&labels.ours, &key);
            } else {
                return line_kept(path, lm, None);
            }
            let merged = whole_file_conflict(base, ours, theirs, &labels, &opts.line);
            (
                MergeOutcome::Conflict {
                    merged,
                    conflicts: 1,
                },
                Some(0),
            )
        }
        Structured::Unsupported if format == Format::PreCommit => {
            return plain_yaml_report(path, base, ours, theirs, opts);
        }
        Structured::Unsupported => return None,
        Structured::Clean(text) => (MergeOutcome::Clean(text), None),
        Structured::Conflict(key) => {
            let lm = whole_lines(base, ours, theirs, &opts.line);
            if let Some(key) = toml_break(&lm) {
                breaks = 1;
                config_break = Some(key.clone());
                labels.ours = toml_break_label(&labels.ours, &key);
            } else if lm.is_clean() && matches!(format, Format::JsonConfig | Format::Toml) {
                let restored = match format {
                    Format::Toml => toml::restored_deletion(base, ours, theirs, &lm.text),
                    _ => None,
                };
                if let Some(key) = restored {
                    refused_clean = true;
                    labels.ours = toml_restore_label(&labels.ours, &key);
                } else if let Some(key) = toml_moved(&lm) {
                    refused_clean = true;
                    labels.ours = toml_moved_label(&labels.ours, &key);
                } else if let Some(key) = json_repeat(&lm) {
                    refused_clean = true;
                    labels.ours = json_repeat_label(&labels.ours, &key);
                } else {
                    return line_kept(path, lm, Some(key.unwrap_or_default()));
                }
            }
            let outcome = if lm.is_clean() {
                let marked = if format == Format::Json {
                    // In its own scope: a conflict reports no bumps, so one
                    // resolved outside the markers would go unmentioned.
                    let (marked, bumps) = with_bump_policy(bump::policy(), || {
                        json::merge_marking_arrays(base, ours, theirs, &labels, &opts.line)
                    });
                    marked.filter(|_| bumps.is_empty())
                } else {
                    None
                };
                let (merged, conflicts) = marked.unwrap_or_else(|| {
                    let whole = whole_file_conflict(base, ours, theirs, &labels, &opts.line);
                    (whole, 1)
                });
                MergeOutcome::Conflict { merged, conflicts }
            } else {
                MergeOutcome::Conflict {
                    merged: lm.text,
                    conflicts: lm.conflicts,
                }
            };
            (outcome, Some(lm.conflicts))
        }
    };
    Some(MergeReport {
        outcome,
        strategy: MergeStrategy::Entity,
        entities: None,
        import_sets: 0,
        line_conflicts,
        breaks,
        refused_clean,
        config_clash: None,
        config_break,
        git_text_taken: false,
    })
}

/// [`merge_with`] in the caller's bump scope. Bumps count only when this merge
/// is clean: a conflict writes the line merge's text, where nothing was
/// resolved.
fn merge_in_scope(
    format: Format,
    base: &str,
    ours: &str,
    theirs: &str,
    opts: &MergeOptions,
) -> Structured {
    let before = resolved_bumps();
    let structured = merge_with(format, base, ours, theirs, opts.line.diff_algorithm);
    if !matches!(structured, Structured::Clean(_)) {
        forget_bumps(before);
    }
    structured
}

/// The merge of a file by its path alone, for one without a [`Format`] or
/// with one that comes after the line merge ([`Format::after_line_merge`]):
/// git's line merge with the check or the sorted-list merge for its kind.
/// `None` for any other file.
fn formatless_report(
    path: &Path,
    base: &str,
    ours: &str,
    theirs: &str,
    opts: &MergeOptions,
) -> Option<MergeReport> {
    if is_yaml_name(path) {
        return plain_yaml_report(path, base, ours, theirs, opts);
    }
    if let Some(flavor) = dotenv::flavor(path) {
        return checked_line_report(
            path,
            base,
            ours,
            theirs,
            opts,
            key_twice_label,
            |sides, merged| dotenv::added_twice(flavor, sides, merged),
        );
    }
    if line_set::is_text_list_path(path) {
        return text_list_report(path, base, ours, theirs, opts);
    }
    let file = NamedFile::for_path(path)?;
    checked_line_report(
        path,
        base,
        ours,
        theirs,
        opts,
        file.label(),
        |sides, merged| file.added_twice(sides, merged),
    )
}

/// The merge of a file whose format comes after the line merge
/// ([`Format::after_line_merge`]): [`formatless_report`], unless that leaves
/// git's own conflict and the format's module merges it cleanly.
fn after_line_report(
    format: Format,
    path: &Path,
    base: &str,
    ours: &str,
    theirs: &str,
    opts: &MergeOptions,
) -> Option<MergeReport> {
    let mut report = formatless_report(path, base, ours, theirs, opts)?;
    if matches!(report.outcome, MergeOutcome::Conflict { .. })
        && matches!(report.strategy, MergeStrategy::Line(_))
    {
        if let Structured::Clean(text) = merge_in_scope(format, base, ours, theirs, opts) {
            report.outcome = MergeOutcome::Clean(text);
            report.strategy = MergeStrategy::Entity;
        }
    }
    Some(report)
}

/// Whether the file name ends in `.yaml` or `.yml`.
fn is_yaml_name(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == "yaml" || e == "yml")
}

/// The merge of a YAML file no structured merge handles: git's line merge,
/// unless it is clean and holds a key twice that both sides added
/// ([`yaml::added_twice`]). Then the key merge when that is clean (the same
/// value on both sides, kept once), else one whole-file conflict whose
/// opening marker names the key.
fn plain_yaml_report(
    path: &Path,
    base: &str,
    ours: &str,
    theirs: &str,
    opts: &MergeOptions,
) -> Option<MergeReport> {
    let sides = [base, ours, theirs];
    let mut labels = line::Labels::default();
    let lm = whole_lines(base, ours, theirs, &opts.line);
    let twice = lm
        .is_clean()
        .then(|| yaml::added_twice(sides, &lm.text))
        .flatten();
    let Some(key) = twice else {
        return line_kept(path, lm, None);
    };
    let (outcome, refused_clean) = match yaml::merge(base, ours, theirs) {
        Structured::Clean(text) if yaml::added_twice(sides, &text).is_none() => {
            (MergeOutcome::Clean(text), false)
        }
        _ => {
            labels.ours = yaml_twice_label(&labels.ours, &key);
            let merged = whole_file_conflict(base, ours, theirs, &labels, &opts.line);
            let conflicts = 1;
            (MergeOutcome::Conflict { merged, conflicts }, true)
        }
    };
    Some(MergeReport {
        outcome,
        strategy: MergeStrategy::Entity,
        entities: None,
        import_sets: 0,
        line_conflicts: Some(0),
        breaks: 0,
        refused_clean,
        config_clash: None,
        config_break: None,
        git_text_taken: false,
    })
}

/// The merge of a `*.txt` file that may be a sorted list: git's line merge,
/// unless it conflicts and [`line_set::merge_text_list`] is clean.
fn text_list_report(
    path: &Path,
    base: &str,
    ours: &str,
    theirs: &str,
    opts: &MergeOptions,
) -> Option<MergeReport> {
    let lm = whole_lines(base, ours, theirs, &opts.line);
    if lm.is_clean() {
        return line_kept(path, lm, None);
    }
    let Structured::Clean(text) = line_set::merge_text_list(base, ours, theirs) else {
        return line_kept(path, lm, None);
    };
    Some(MergeReport {
        outcome: MergeOutcome::Clean(text),
        strategy: MergeStrategy::Entity,
        entities: None,
        import_sets: 0,
        line_conflicts: Some(lm.conflicts),
        breaks: 0,
        refused_clean: false,
        config_clash: None,
        config_break: None,
        git_text_taken: false,
    })
}

/// A kind of file that merges by lines, with its own module checking a clean
/// result for a name both sides added.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NamedFile {
    /// `*.proto`.
    Proto,
    /// `*.graphql`, `*.gql`.
    Graphql,
    /// `*.tf`.
    Terraform,
    /// `*.prisma`.
    Prisma,
}

impl NamedFile {
    /// The kind for a path, from its extension; `None` for any other file and
    /// for one a language claims.
    fn for_path(path: &Path) -> Option<Self> {
        let file = match path.extension()?.to_str()? {
            "proto" => Self::Proto,
            "graphql" | "gql" => Self::Graphql,
            "tf" => Self::Terraform,
            "prisma" => Self::Prisma,
            _ => return None,
        };
        crate::Language::from_path(path).is_none().then_some(file)
    }

    /// The label of the conflict kept for the name [`NamedFile::added_twice`]
    /// returns.
    fn label(self) -> fn(&str, &str) -> String {
        match self {
            Self::Prisma => prisma_label,
            Self::Proto | Self::Graphql | Self::Terraform => key_twice_label,
        }
    }

    /// The first name `merged` repeats in a block more often than each of
    /// `sides` (base, ours, theirs) does, from the file's own module. For
    /// `*.prisma` it can also be one that is in the wrong block or lost.
    fn added_twice(self, sides: [&str; 3], merged: &str) -> Option<String> {
        match self {
            Self::Proto => added_twice_proto::added_twice(sides, merged),
            Self::Graphql => added_twice_graphql::added_twice(sides, merged),
            Self::Terraform => added_twice_terraform::added_twice(sides, merged),
            Self::Prisma => added_twice_prisma::added_twice(sides, merged),
        }
    }
}

/// The merge of a file that has only a check ([`dotenv`], [`NamedFile`]):
/// git's line merge, unless it is clean and `added_twice`, given base, ours
/// and theirs and the merged text, names a key that both sides added. Then
/// one whole-file conflict whose opening marker, written by `label`, names
/// the key.
fn checked_line_report(
    path: &Path,
    base: &str,
    ours: &str,
    theirs: &str,
    opts: &MergeOptions,
    label: fn(&str, &str) -> String,
    added_twice: impl FnOnce([&str; 3], &str) -> Option<String>,
) -> Option<MergeReport> {
    let mut labels = line::Labels::default();
    let lm = whole_lines(base, ours, theirs, &opts.line);
    let twice = lm
        .is_clean()
        .then(|| added_twice([base, ours, theirs], &lm.text))
        .flatten();
    let Some(key) = twice else {
        return line_kept(path, lm, None);
    };
    labels.ours = label(&labels.ours, &key);
    Some(MergeReport {
        outcome: MergeOutcome::Conflict {
            merged: whole_file_conflict(base, ours, theirs, &labels, &opts.line),
            conflicts: 1,
        },
        strategy: MergeStrategy::Entity,
        entities: None,
        import_sets: 0,
        line_conflicts: Some(0),
        breaks: 0,
        refused_clean: true,
        config_clash: None,
        config_break: None,
        git_text_taken: false,
    })
}

/// The report of `lm`, git's line merge of a config file that
/// [`merge_report`] already ran and leaves the result to: exactly what the
/// caller's line fallback for a file no language claims reports, so the
/// line merge is not run a second time, with `config_clash` set (see
/// [`MergeReport::config_clash`]). `None` when a language claims `path`:
/// then the caller decides, as it would without this.
fn line_kept(
    path: &Path,
    lm: line::LineMerge,
    config_clash: Option<String>,
) -> Option<MergeReport> {
    if crate::Language::from_path(path).is_some() {
        return None;
    }
    let conflicts = lm.conflicts;
    let outcome = if lm.is_clean() {
        MergeOutcome::Clean(lm.text)
    } else {
        MergeOutcome::Conflict {
            merged: lm.text,
            conflicts,
        }
    };
    Some(MergeReport {
        outcome,
        strategy: MergeStrategy::Line(FallbackReason::UnsupportedLanguage),
        entities: None,
        import_sets: 0,
        line_conflicts: Some(conflicts),
        breaks: 0,
        refused_clean: false,
        config_clash,
        config_break: None,
        git_text_taken: false,
    })
}

/// The opening-marker label of the whole-file conflict kept for a TOML
/// break, `ours` followed by a note in the `(yonk: ...)` form the driver
/// uses to name a conflict's entity, which names the key in backticks:
/// ``ours (yonk: git's line merge defines TOML key `a.z` twice)``.
fn toml_break_label(ours: &str, key: &str) -> String {
    format!("{ours} (yonk: git's line merge defines TOML key `{key}` twice)")
}

/// [`toml_break_label`] for a YAML key, cut like a clash key.
fn yaml_twice_label(ours: &str, key: &str) -> String {
    let key: String = key.chars().take(MAX_CLASH_KEY_CHARS).collect();
    format!("{ours} (yonk: git's line merge defines YAML key `{key}` twice)")
}

/// A key [`checked_line_report`] names, cut like a clash key. A decoded `\n`
/// in it must not break the marker line.
fn marker_key(key: &str) -> String {
    key.chars()
        .take(MAX_CLASH_KEY_CHARS)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// [`yaml_twice_label`] for a key [`checked_line_report`] names.
fn key_twice_label(ours: &str, key: &str) -> String {
    let key = marker_key(key);
    format!("{ours} (yonk: git's line merge defines key `{key}` twice)")
}

/// The label for `*.prisma`, true of each reason its check refuses a merge
/// for: a name twice in a block, in the wrong block or lost from its own.
fn prisma_label(ours: &str, key: &str) -> String {
    let key = marker_key(key);
    format!("{ours} (yonk: git's line merge doubles, misplaces or loses key `{key}`)")
}

fn toml_moved_label(ours: &str, key: &str) -> String {
    format!("{ours} (yonk: git's line merge moves TOML key `{key}` into another table)")
}

fn toml_restore_label(ours: &str, key: &str) -> String {
    format!("{ours} (yonk: git's line merge restores TOML key `{key}` that one side deleted)")
}

fn json_repeat_label(ours: &str, key: &str) -> String {
    format!("{ours} (yonk: git's line merge holds JSON key `{key}` twice)")
}

/// One conflict over the whole file, for a structural conflict that the line
/// merge would have merged cleanly. Coarse, but never a wrong clean merge.
pub fn whole_file_conflict(
    base: &str,
    ours: &str,
    theirs: &str,
    labels: &line::Labels,
    opts: &line::MergeOptions,
) -> String {
    let size = match opts.marker_size {
        0 => line::DEFAULT_MARKER_SIZE,
        n => n.min(line::MAX_MARKER_SIZE),
    };
    let eol = if ours.contains("\r\n") { "\r\n" } else { "\n" };
    let mut out = String::with_capacity(base.len() + ours.len() + theirs.len() + 4 * size + 32);
    let section = |out: &mut String, ch: char, label: &str, body: Option<&str>| {
        for _ in 0..size {
            out.push(ch);
        }
        if !label.is_empty() {
            out.push(' ');
            out.push_str(label);
        }
        out.push_str(eol);
        if let Some(body) = body {
            out.push_str(body);
            if !body.is_empty() && !body.ends_with('\n') {
                out.push_str(eol);
            }
        }
    };
    section(&mut out, '<', &labels.ours, Some(ours));
    if opts.style != line::ConflictStyle::Merge {
        section(&mut out, '|', &labels.base, Some(base));
    }
    section(&mut out, '=', "", Some(theirs));
    section(&mut out, '>', &labels.theirs, None);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every format that takes the higher version reports the bump under
    /// [`bump::BumpPolicy::Higher`] and keeps a conflict under
    /// [`bump::BumpPolicy::Conflict`].
    #[test]
    fn bump_policy_and_report_per_format() {
        macro_rules! fixture {
            ($case:literal) => {
                [
                    include_str!(concat!("fixtures/", $case, "/base")).to_owned(),
                    include_str!(concat!("fixtures/", $case, "/ours")).to_owned(),
                    include_str!(concat!("fixtures/", $case, "/theirs")).to_owned(),
                ]
            };
        }
        let pkg = |v: &str| {
            format!("{{\n  \"name\": \"a\",\n  \"dependencies\": {{\n    \"express\": \"{v}\"\n  }}\n}}\n")
        };
        let req = |v: &str| format!("flask==3.0.0\nrequests=={v}\n");
        let pre = |v: &str| {
            format!("repos:\n  - repo: https://github.com/psf/black\n    rev: {v}\n    hooks:\n      - id: black\n")
        };
        let pre_changed = |v: &str, id: &str| {
            format!("repos:\n  - repo: https://github.com/psf/black\n    rev: {v}\n    hooks:\n      - id: {id}\n")
        };
        let gha = |v: &str| {
            format!("jobs:\n  b:\n    steps:\n      - uses: actions/checkout@{v}\n      - run: x\n")
        };
        // (key, ours' value, theirs' value, side taken)
        type Want = (&'static str, &'static str, &'static str, bump::Side);
        let cases: Vec<(&str, [String; 3], Want)> = vec![
            (
                "package.json",
                [pkg("^4.17.1"), pkg("^4.18.2"), pkg("^4.21.0")],
                (
                    "dependencies.express",
                    "^4.18.2",
                    "^4.21.0",
                    bump::Side::Theirs,
                ),
            ),
            (
                "package-lock.json",
                fixture!("package_lock_release_version_bumps"),
                ("version", "1.1.0", "1.0.1", bump::Side::Ours),
            ),
            (
                "Cargo.lock",
                fixture!("cargo_lock_divergent_bump"),
                ("serde", "1.0.220", "1.0.221", bump::Side::Theirs),
            ),
            (
                "requirements.txt",
                [req("2.31.0"), req("2.32.0"), req("2.31.1")],
                ("requests", "2.32.0", "2.31.1", bump::Side::Ours),
            ),
            (
                ".pre-commit-config.yaml",
                [pre("24.1.0"), pre("24.2.0"), pre("24.3.0")],
                (
                    "https://github.com/psf/black",
                    "24.2.0",
                    "24.3.0",
                    bump::Side::Theirs,
                ),
            ),
            (
                ".pre-commit-config.yaml",
                [
                    pre_changed("24.1.0", "black"),
                    pre_changed("24.2.0", "black-jupyter"),
                    pre_changed("24.3.0", "black"),
                ],
                (
                    "https://github.com/psf/black",
                    "24.2.0",
                    "24.3.0",
                    bump::Side::Theirs,
                ),
            ),
            (
                ".github/workflows/ci.yml",
                [gha("v4.1.0"), gha("v4.2.0"), gha("v4.1.7")],
                ("actions/checkout", "v4.2.0", "v4.1.7", bump::Side::Ours),
            ),
        ];
        for (path, [b, o, t], (key, ov, tv, side)) in cases {
            let format = format_for(Path::new(path)).unwrap();
            let run = |policy| {
                merge_with_policy(format, &b, &o, &t, line::DiffAlgorithm::default(), policy)
            };
            let (merged, bumps) = run(bump::BumpPolicy::Higher);
            assert!(matches!(merged, Structured::Clean(_)), "{path}: {merged:?}");
            assert!(
                bumps.iter().any(|x| x.key == key
                    && x.ours.ends_with(ov)
                    && x.theirs.ends_with(tv)
                    && x.taken == side),
                "{path}: {bumps:?}"
            );
            // Not clean: a structural conflict, or Unsupported, where the
            // line merge then conflicts on the two bumped lines.
            let (merged, bumps) = run(bump::BumpPolicy::Conflict);
            assert!(
                !matches!(merged, Structured::Clean(_)),
                "{path}: {merged:?}"
            );
            assert!(bumps.is_empty(), "{path}: {bumps:?}");
            // Outside a scope the default policy applies and nothing leaks.
            assert!(
                matches!(merge(format, &b, &o, &t), Structured::Clean(_)),
                "{path}"
            );
            assert_eq!(bump::policy(), bump::BumpPolicy::Higher);
        }
    }

    /// Scopes nest, and a conflicted structured merge reports no bump.
    #[test]
    fn bump_scopes_nest_and_conflicts_report_nothing() {
        let pkg = |e: &str, l: &str| {
            format!("{{\n  \"dependencies\": {{\n    \"express\": \"{e}\",\n    \"lodash\": \"{l}\"\n  }}\n}}\n")
        };
        let (b, o, t) = (
            pkg("^4.0.0", "^4.0.0"),
            pkg("^4.1.0", "^4.1.0"),
            pkg("^4.2.0", "^3.0.0"),
        );
        let ((inner, inner_bumps), outer_bumps) =
            with_bump_policy(bump::BumpPolicy::Conflict, || {
                with_bump_policy(bump::BumpPolicy::Higher, || {
                    let r = merge_report(
                        Path::new("package.json"),
                        &b,
                        &o,
                        &t,
                        &MergeOptions::default(),
                    );
                    (r, bump::policy())
                })
            });
        // express resolves, lodash (a downgrade) conflicts: nothing reported.
        assert!(inner.0.is_some_and(|r| r.outcome.conflicts() > 0));
        assert_eq!(inner.1, bump::BumpPolicy::Higher);
        assert!(inner_bumps.is_empty() && outer_bumps.is_empty());
        assert_eq!(bump::policy(), bump::BumpPolicy::Higher);
    }

    /// Each format names the first key both sides changed differently.
    #[test]
    fn conflicts_carry_the_clashing_key() {
        let json = |a: &str| {
            format!("{{\n  \"dependencies\": {{\n    \"typescript\": \"{a}\"\n  }}\n}}\n")
        };
        let npm = |v: &str, x: &str| {
            format!("{{\n  \"version\": \"{v}\",\n  \"dependencies\": {{\n    \"x\": \"{x}\"\n  }}\n}}\n")
        };
        let go_sum = |h: &str| format!("github.com/a/x v1.0.0 h1:{h}=\n");
        let go_mod = |go: &str, c: &str| format!("module m\n\ngo {go}\n\nrequire a.b/c {c}\n");
        let cargo = |checksum: &str| {
            format!("version = 4\n\n[[package]]\nname = \"a\"\nversion = \"1.0.0\"\nchecksum = \"{checksum}\"\n")
        };
        let yarn =
            |v: &str| format!("# yarn lockfile v1\n\n\n\"@s/c@^3.0.0\":\n  version \"{v}\"\n");
        let md = |intro: &str, usage: &str| {
            format!("{intro}\n\n# Tool\n\n## Usage\n\n{usage}\n\n## License\n\nMIT\n")
        };
        let cases: Vec<(&str, String, String, String, Option<&str>)> = vec![
            (
                "package.json",
                json("1"),
                json("2"),
                json("3"),
                Some("dependencies.typescript"),
            ),
            // The project's own version is reconciled, not a clash.
            (
                "package-lock.json",
                npm("1.0.0", "1"),
                npm("1.1.0", "2"),
                npm("1.2.0", "3"),
                Some("dependencies.x"),
            ),
            (
                "go.sum",
                go_sum("AAA"),
                go_sum("BBB"),
                go_sum("CCC"),
                Some("github.com/a/x@v1.0.0"),
            ),
            (
                "go.mod",
                go_mod("1.21", "v1.0.0"),
                go_mod("1.22", "v1.0.0"),
                go_mod("1.23", "v1.0.0"),
                Some("go"),
            ),
            (
                "go.mod",
                go_mod("1.21", "v1.0.0"),
                go_mod("1.21", "v1.1.0"),
                go_mod("1.21", "v1.2.0"),
                Some("a.b/c"),
            ),
            (
                "Cargo.lock",
                cargo("a0"),
                cargo("a1"),
                cargo("a2"),
                Some("package.a"),
            ),
            (
                "yarn.lock",
                yarn("3.0.0"),
                yarn("3.0.1"),
                yarn("3.0.2"),
                Some("@s/c"),
            ),
            (
                "README.md",
                md("x", "a"),
                md("x", "b"),
                md("x", "c"),
                Some("Usage"),
            ),
            (
                "README.md",
                md("x", "a"),
                md("y", "a"),
                md("z", "a"),
                Some("(top)"),
            ),
        ];
        for (path, base, ours, theirs, want) in &cases {
            let format = format_for(Path::new(path)).unwrap();
            let got = merge(format, base, ours, theirs);
            assert_eq!(got, Structured::Conflict(want.map(str::to_owned)), "{path}");
            // Not a clash: no key.
            let clean = merge(format, base, ours, base);
            assert_eq!(clean.clash_key(), None, "{path}");
        }
    }

    #[test]
    fn clash_keys_are_cut_to_the_limit() {
        let long = "k".repeat(MAX_CLASH_KEY_CHARS + 20);
        let got = Structured::conflict_on(&long);
        assert_eq!(got.clash_key().map(str::len), Some(MAX_CLASH_KEY_CHARS));
        assert!(got.is_conflict());
        assert_eq!(Structured::unnamed_conflict().clash_key(), None);
        assert!(!Structured::Unsupported.is_conflict());
    }

    #[test]
    fn formats_by_file_name() {
        let cases: &[(&str, Option<Format>)] = &[
            ("package.json", Some(Format::Json)),
            ("web/ui/package.json", Some(Format::Json)),
            ("package-lock.json", Some(Format::NpmLock)),
            ("npm-shrinkwrap.json", Some(Format::NpmLock)),
            ("web/ui/pnpm-lock.yaml", Some(Format::PnpmLock)),
            ("tsconfig.json", Some(Format::JsonConfig)),
            ("web/.eslintrc.json", Some(Format::JsonConfig)),
            ("composer.json", Some(Format::JsonConfig)),
            ("src/App/packages.lock.json", None),
            (".json", None),
            ("tsconfig.jsonc", None),
            ("go.sum", Some(Format::GoSum)),
            ("e2e/go.sum", Some(Format::GoSum)),
            ("go.work.sum", Some(Format::GoSum)),
            ("a/go.work.sum", Some(Format::GoSum)),
            ("go.work", None),
            ("go.work.sum.bak", None),
            ("mygo.work.sum", None),
            ("go.mod", Some(Format::GoMod)),
            ("tools/go.mod", Some(Format::GoMod)),
            (
                "Cargo.lock",
                Some(Format::TomlLock(toml_lock::Flavor::Cargo)),
            ),
            ("py/uv.lock", Some(Format::TomlLock(toml_lock::Flavor::Uv))),
            (
                "poetry.lock",
                Some(Format::TomlLock(toml_lock::Flavor::Poetry)),
            ),
            ("web/yarn.lock", Some(Format::YarnLock)),
            ("pom.xml", Some(Format::XmlDeps)),
            ("svc/pom.xml", Some(Format::XmlDeps)),
            ("src/App/App.csproj", Some(Format::XmlDeps)),
            (".csproj", None),
            ("App.csproj.user", None),
            ("pom.xml.bak", None),
            ("src/Lib/Lib.fsproj", Some(Format::XmlDeps)),
            ("App.vbproj", Some(Format::XmlDeps)),
            (".fsproj", None),
            (".vbproj", None),
            ("App.fsproj.user", None),
            ("Directory.Packages.props", Some(Format::XmlDeps)),
            ("src/Directory.Packages.props", Some(Format::XmlDeps)),
            ("Directory.Build.props", None),
            ("Directory.Packages.props.bak", None),
            ("web.xml", None),
            ("Cargo.toml", Some(Format::Toml)),
            ("py/pyproject.toml", Some(Format::Toml)),
            ("ruff.toml", Some(Format::Toml)),
            (".toml", None),
            ("CHANGELOG.md", Some(Format::Changelog)),
            ("History.md", Some(Format::Changelog)),
            ("CHANGES.rst", Some(Format::Changelog)),
            ("docs/changes.md", Some(Format::Changelog)),
            ("NEWS", Some(Format::Changelog)),
            ("history.py", None),
            ("README.md", Some(Format::Markdown)),
            ("docs/guide.markdown", Some(Format::Markdown)),
            ("docs/a.mdx", Some(Format::Markdown)),
            ("CHANGELOG.mdx", None),
            ("notes.txt", Some(Format::HeadedList)),
            ("LICENSE.txt", None),
            ("src/CMakeLists.txt", None),
            ("robots.txt", None),
            ("my-requirements/dev.txt", None),
            ("notes.TXT", Some(Format::HeadedList)),
            ("notes.txt.bak", None),
            ("db/schema.prisma", Some(Format::PrismaFields)),
            ("schema.PRISMA", None),
            (".env.example", None),
            (".env", None),
            ("conf/app.yaml", Some(Format::YamlSideBySide)),
            ("app.YML", None),
            ("src/main.go", None),
            (".github/workflows/ci.yml", Some(Format::GhaPins)),
            ("action.yaml", Some(Format::GhaPins)),
            ("ci.yml", Some(Format::YamlSideBySide)),
            ("docker-compose.yml", Some(Format::YamlConfig)),
            (
                "deploy/docker-compose.override.yaml",
                Some(Format::YamlConfig),
            ),
            ("compose.yaml", Some(Format::YamlConfig)),
            ("compose.dev.yml", Some(Format::YamlConfig)),
            // A workflow named like a Compose file is still a workflow.
            (".github/workflows/compose.yml", Some(Format::GhaPins)),
            ("docker-compose.yml.bak", None),
            ("composer.yml", Some(Format::YamlSideBySide)),
        ];
        for (path, want) in cases {
            assert_eq!(format_for(Path::new(path)), *want, "{path}");
        }
    }

    #[test]
    fn every_attr_path_pattern_is_recognised() {
        for p in ATTR_PATH_PATTERNS {
            let rel = p.strip_prefix("**/").expect(p);
            assert!(!rel.contains("**"), "{p}");
            let want = if rel.starts_with(".github/workflows/") {
                Some(Format::GhaPins)
            } else {
                Some(Format::LineSet(line_set::Flavor::Requirements))
            };
            for dir in ["", "a/", "a/b/"] {
                let path = format!("{dir}{}", rel.replace('*', "dev"));
                assert_eq!(format_for(Path::new(&path)), want, "{p}: {path}");
            }
        }
    }

    #[test]
    fn every_attr_pattern_is_recognised() {
        for p in ATTR_PATTERNS {
            let format = format_for(Path::new(p));
            // Merged by lines with the `dotenv` check only.
            assert_eq!(format.is_none(), *p == ".env.example", "{p}");
            // Changelogs are routed by the changelog globs, not by name.
            assert_ne!(format, Some(Format::Changelog), "{p}");
        }
    }

    /// The files that had a format before the last six patterns of
    /// [`ATTR_PATTERNS`] were added still have the same one.
    #[test]
    fn earlier_patterns_keep_their_format() {
        use line_set::Flavor::{Ignore, Requirements};
        use toml_lock::Flavor::{Cargo, Poetry, Uv};
        let by_name = [
            ("package.json", Format::Json),
            ("package-lock.json", Format::NpmLock),
            ("npm-shrinkwrap.json", Format::NpmLock),
            ("pnpm-lock.yaml", Format::PnpmLock),
            ("go.sum", Format::GoSum),
            ("go.mod", Format::GoMod),
            ("Cargo.lock", Format::TomlLock(Cargo)),
            ("uv.lock", Format::TomlLock(Uv)),
            ("poetry.lock", Format::TomlLock(Poetry)),
            ("yarn.lock", Format::YarnLock),
            ("bun.lock", Format::BunLock),
            ("pom.xml", Format::XmlDeps),
            ("*.csproj", Format::XmlDeps),
            ("*.fsproj", Format::XmlDeps),
            ("*.vbproj", Format::XmlDeps),
            ("Directory.Packages.props", Format::XmlDeps),
            ("*.md", Format::Markdown),
            ("*.markdown", Format::Markdown),
            ("requirements*.txt", Format::LineSet(Requirements)),
            ("constraints*.txt", Format::LineSet(Requirements)),
            (".gitignore", Format::LineSet(Ignore)),
            (".dockerignore", Format::LineSet(Ignore)),
            (".npmignore", Format::LineSet(Ignore)),
            ("action.yml", Format::GhaPins),
            ("action.yaml", Format::GhaPins),
            (".pre-commit-config.yaml", Format::PreCommit),
            ("docker-compose.yml", Format::YamlConfig),
            ("docker-compose.yaml", Format::YamlConfig),
            ("docker-compose.*.yml", Format::YamlConfig),
            ("docker-compose.*.yaml", Format::YamlConfig),
            ("compose.yml", Format::YamlConfig),
            ("compose.yaml", Format::YamlConfig),
            ("compose.*.yml", Format::YamlConfig),
            ("compose.*.yaml", Format::YamlConfig),
            ("*.json", Format::JsonConfig),
            ("*.toml", Format::Toml),
        ];
        // The table holds every pattern but the new ones, in order.
        let (earlier, new) = ATTR_PATTERNS.split_at(by_name.len());
        assert_eq!(by_name.map(|(p, _)| p), earlier);
        assert_eq!(
            new,
            [
                "*.txt",
                "*.prisma",
                ".env.example",
                "*.yml",
                "*.yaml",
                "*.mdx",
                "go.work.sum"
            ]
        );
        let by_path = [
            ("requirements/dev.txt", Format::LineSet(Requirements)),
            ("a/requirements/dev.in", Format::LineSet(Requirements)),
            ("constraints/py311.txt", Format::LineSet(Requirements)),
            ("constraints/py311.in", Format::LineSet(Requirements)),
            (".github/workflows/ci.yml", Format::GhaPins),
            ("a/.github/workflows/ci.yaml", Format::GhaPins),
            ("CHANGES.txt", Format::Changelog),
            ("CHANGELOG.txt", Format::Changelog),
        ];
        for (pattern, want) in by_name.into_iter().chain(by_path) {
            for dir in ["", "a/b/"] {
                let path = format!("{dir}{}", pattern.replace('*', "dev"));
                assert_eq!(format_for(Path::new(&path)), Some(want), "{path}");
            }
            assert!(!want.line_only(), "{pattern}");
        }
        for glob in changelog::ATTR_PATTERNS {
            let path = glob.replace('*', ".md");
            let want = Some(Format::Changelog);
            assert_eq!(format_for(Path::new(&path)), want, "{path}");
        }
    }

    /// The rules these files had before they had a format still apply: a
    /// sorted list merges, a name added twice is refused, and git's result
    /// stands everywhere else.
    #[test]
    fn formats_after_the_line_merge_keep_the_earlier_rules() {
        let o = MergeOptions::default();
        let report = |path: &str, [base, ours, theirs]: [&str; 3]| {
            merge_report(Path::new(path), base, ours, theirs, &o).unwrap()
        };
        let base: String = (10..40).map(|i| format!("w{i}\n")).collect();
        let ours = base.replace("w20\n", "w20\nw20a\n");
        let theirs = base.replace("w20\n", "w20\nw20b\n");
        let both = base.replace("w20\n", "w20\nw20a\nw20b\n");
        for sides in [[&*base, &ours, &theirs], [&base, &theirs, &ours]] {
            let r = report("words.txt", sides);
            assert_eq!(r.outcome, MergeOutcome::Clean(both.clone()));
            assert_eq!(r.strategy, MergeStrategy::Entity);
            assert_eq!(r.line_conflicts, Some(1));
        }

        let yaml = [
            "a: 1\nb: 1\nc: 1\n",
            "n: 1\na: 1\nb: 1\nc: 1\n",
            "a: 1\nb: 1\nc: 1\nn: 2\n",
        ];
        for path in ["app.yml", "app.yaml"] {
            for sides in [yaml, [yaml[0], yaml[2], yaml[1]]] {
                let r = report(path, sides);
                assert!(r.refused_clean, "{path} {r:?}");
                assert!(r.outcome.text().contains("defines YAML key `n` twice"));
            }
        }

        let env = [
            "A=1\nB=1\nC=1\n",
            "N=1\nA=1\nB=1\nC=1\n",
            "A=1\nB=1\nC=1\nN=2\n",
        ];
        assert!(report(".env.example", env).refused_clean);

        // Git's conflict stands, reported as the line fallback would.
        let line = MergeStrategy::Line(FallbackReason::UnsupportedLanguage);
        for path in [
            "notes.txt",
            "a.prisma",
            "app.yml",
            "app.yaml",
            ".env.example",
        ] {
            let [base, ours, theirs] = CLASH;
            let labels = line::Labels::default();
            let git = line::merge_lines_with_options(base, ours, theirs, &labels, &o.line);
            let r = report(path, CLASH);
            assert_eq!(r.outcome.text(), git.text, "{path}");
            assert_eq!(r.outcome.conflicts(), git.conflicts, "{path}");
            assert_eq!(r.strategy, line, "{path}");
        }
    }

    #[test]
    fn empty_formats_merge_nothing() {
        for format in [
            Format::HeadedList,
            Format::PrismaFields,
            Format::YamlSideBySide,
        ] {
            assert!(format.line_only() && format.after_line_merge());
            let got = merge(format, "a\n", "b\n", "a\n");
            assert_eq!(got, Structured::Unsupported, "{format:?}");
        }
    }

    /// The fixture cases: each directory under `src/structured/fixtures`
    /// with a `path` file, or one level down in a group (`xml/<case>`), and
    /// each `tests/fixtures/bumps/<group>/<case>`.
    fn fixture_dirs() -> Vec<std::path::PathBuf> {
        let dir = crate::test_support::manifest_dir().join("src/structured/fixtures");
        let list = |d: &Path| -> Vec<std::path::PathBuf> {
            std::fs::read_dir(d)
                .unwrap()
                .map(|e| e.unwrap().path())
                .collect()
        };
        let mut dirs = Vec::new();
        for d in list(&dir) {
            // Markdown cases have their own tests (`markdown.rs`).
            if d.ends_with("markdown") {
                continue;
            }
            // Real merges replayed against the human's file, some under
            // another side order (`changelog.rs`).
            if d.ends_with("changelog_human") {
                continue;
            }
            if d.join("path").exists() {
                dirs.push(d);
            } else {
                // A group may also hold regression cases with tests of their
                // own, which git merges cleanly (`toml/flask_*`).
                dirs.extend(
                    list(&d)
                        .into_iter()
                        .filter(|d| !d.join("git_expected").exists()),
                );
            }
        }
        // Both-sides bump cases: `tests/fixtures/bumps/<group>/<case>`.
        let bumps = crate::test_support::manifest_dir().join("../../tests/fixtures/bumps");
        if bumps.is_dir() {
            for g in list(&bumps) {
                dirs.extend(list(&g).into_iter().filter(|d| d.join("path").exists()));
            }
        }
        dirs.sort();
        dirs
    }

    /// `src/structured/fixtures/<case>/{path,base,ours,theirs}` plus
    /// `expected` (must merge clean, byte for byte, where git's line merge
    /// conflicts) or `expect_conflict` (must conflict, with markers).
    #[test]
    fn fixture_cases() {
        let dirs = fixture_dirs();
        let mut seen = std::collections::BTreeMap::<&str, (usize, usize)>::new();
        for case in &dirs {
            let read = |f: &str| std::fs::read_to_string(case.join(f)).unwrap();
            let path = read("path");
            let path = Path::new(path.trim());
            let (base, ours, theirs) = (read("base"), read("ours"), read("theirs"));
            let format = format_for(path).unwrap_or_else(|| panic!("{case:?}: no format"));
            let tally = seen
                .entry(match format {
                    Format::Json => "json",
                    Format::NpmLock => "package-lock",
                    Format::JsonConfig => "json-config",
                    Format::PnpmLock => "pnpm-lock",
                    Format::GoSum => "go.sum",
                    Format::GoMod => "go.mod",
                    Format::Changelog => "changelog",
                    Format::TomlLock(toml_lock::Flavor::Cargo) => "Cargo.lock",
                    Format::TomlLock(toml_lock::Flavor::Uv) => "uv.lock",
                    Format::TomlLock(toml_lock::Flavor::Poetry) => "poetry.lock",
                    Format::Toml => "toml",
                    Format::YarnLock => "yarn.lock",
                    Format::BunLock => "bun.lock",
                    Format::Markdown => "markdown",
                    Format::XmlDeps => "xml",
                    Format::LineSet(_) => "line-set",
                    Format::GhaPins => "gha",
                    Format::YamlConfig => "yaml-config",
                    Format::PreCommit => "pre-commit",
                    Format::HeadedList => "headed-list",
                    Format::PrismaFields => "prisma-fields",
                    Format::YamlSideBySide => "yaml-side-by-side",
                })
                .or_default();
            let r = crate::merge::merge_files_report(
                path,
                &base,
                &ours,
                &theirs,
                &MergeOptions::default(),
            )
            .unwrap();
            let git = line::merge_lines(&base, &ours, &theirs, &line::Labels::default());
            if case.join("expect_conflict").exists() {
                tally.1 += 1;
                // Changelogs leave conflicts they can't union to the line merge.
                let m = merge(format, &base, &ours, &theirs);
                assert!(!matches!(m, Structured::Clean(_)), "{case:?}: {m:?}");
                if !matches!(
                    format,
                    Format::Changelog
                        | Format::Json
                        | Format::NpmLock
                        | Format::JsonConfig
                        | Format::Toml
                ) {
                    assert!(m.is_conflict(), "{case:?}");
                }
                assert!(r.outcome.conflicts() > 0, "{case:?}: {r:?}");
                assert!(r.outcome.text().contains("<<<<<<< ours\n"), "{case:?}");
            } else {
                tally.0 += 1;
                assert_eq!(r.outcome, MergeOutcome::Clean(read("expected")), "{case:?}");
                assert!(
                    !git.is_clean(),
                    "{case:?}: git's line merge is clean already"
                );
            }
        }
        // Every format: parallel additions merge clean, same key with
        // different values conflicts.
        for f in [
            "json",
            "json-config",
            "package-lock",
            "pnpm-lock",
            "go.sum",
            "go.mod",
            "changelog",
            "Cargo.lock",
            "uv.lock",
            "poetry.lock",
            "toml",
            "yarn.lock",
            "bun.lock",
            "xml",
        ] {
            let (clean, conflict) = seen.get(f).copied().unwrap_or_default();
            assert!(
                clean >= 1 && conflict >= 1,
                "{f}: {clean} clean, {conflict} conflict"
            );
        }
    }

    #[test]
    fn structural_conflict_is_never_clean_even_when_lines_merge() {
        let dir = crate::test_support::manifest_dir()
            .join("src/structured/fixtures/package_json_same_key_far_apart");
        let read = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap();
        let (base, ours, theirs) = (read("base"), read("ours"), read("theirs"));
        let git = line::merge_lines(&base, &ours, &theirs, &line::Labels::default());
        assert!(git.is_clean(), "the line merge must be clean for this case");
        let r = merge_report(
            Path::new("package.json"),
            &base,
            &ours,
            &theirs,
            &MergeOptions::default(),
        )
        .unwrap();
        assert_eq!(r.outcome.conflicts(), 1);
        assert_eq!(r.line_conflicts, Some(0));
        assert!(r.outcome.text().starts_with("<<<<<<< ours\n"));
    }

    /// A conflict around a refused array reports no bumps, with or without a
    /// version both sides bumped elsewhere in the file.
    #[test]
    fn marked_array_conflict_reports_no_bumps() {
        // Both sides edit one element of `files`, on lines git keeps apart.
        let doc = |a: &str, c: &str, dep: &str| {
            format!(
                "{{\n  \"files\": [\n    {{\n      \"a\": \"{a}\",\n      \"b\": 0,\n      \"c\": \"{c}\"\n    }}\n  ],\n  \"dependencies\": {{\n    \"x\": \"{dep}\"\n  }}\n}}\n"
            )
        };
        let base = doc("1", "1", "^1.0.0");
        let report = |ours: &str, theirs: &str| {
            with_bump_policy(bump::BumpPolicy::Higher, || {
                let path = Path::new("package.json");
                merge_report(path, &base, ours, theirs, &MergeOptions::default()).unwrap()
            })
        };
        let (r, bumps) = report(&doc("2", "1", "^1.0.0"), &doc("1", "2", "^1.0.0"));
        assert_eq!(r.line_conflicts, Some(0));
        assert_eq!(r.outcome.conflicts(), 1);
        assert!(r.outcome.text().starts_with("{\n<<<<<<< ours\n"), "{r:?}");
        assert_eq!(bumps, []);

        // Git conflicts on the version too: its own markers stay.
        let (r, bumps) = report(&doc("2", "1", "^1.2.0"), &doc("1", "2", "^1.1.0"));
        assert!(r.line_conflicts > Some(0));
        assert!(r.outcome.conflicts() > 0);
        assert_eq!(bumps, []);
    }

    /// yonk-slg.57: a `tsconfig.json` key changed differently on both sides
    /// conflicts on that key alone (the rest merges, theirs' new key
    /// included); where git's line merge is clean the structural clash is
    /// left to it, so a config file never gets a conflict git wouldn't
    /// have; unreadable JSON goes to the line merge.
    #[test]
    fn json_config_conflicts_on_the_key_only_and_never_worse_than_git() {
        let o = MergeOptions::default();
        let tsconfig = Path::new("tsconfig.json");
        let dir = crate::test_support::manifest_dir()
            .join("src/structured/fixtures/tsconfig_same_key_conflict");
        let read = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap();
        let (base, ours, theirs) = (read("base"), read("ours"), read("theirs"));
        let m = merge(Format::JsonConfig, &base, &ours, &theirs);
        assert_eq!(m.clash_key(), Some("compilerOptions.target"), "{m:?}");
        let r = merge_report(tsconfig, &base, &ours, &theirs, &o).unwrap();
        assert_eq!(r.outcome.conflicts(), 1, "{r:?}");
        let text = r.outcome.text();
        let hunk = &text[text.find("<<<<<<<").unwrap()..text.find(">>>>>>>").unwrap()];
        assert!(hunk.contains("ES2023") && hunk.contains("ES2020"), "{text}");
        assert!(!hunk.contains("exclude"), "{text}");
        assert!(text.contains("\"exclude\": [\"node_modules\"]"), "{text}");

        // The same key added on both sides, at places git keeps apart: a
        // structural clash. Git's line merge is clean but holds the key twice,
        // so it is refused (yonk-b5aq3).
        let base = "{\n  \"a\": 1,\n  \"m\": 1,\n  \"z\": 1\n}\n";
        let ours = "{\n  \"x\": 1,\n  \"a\": 1,\n  \"m\": 1,\n  \"z\": 1\n}\n";
        let theirs = "{\n  \"a\": 1,\n  \"m\": 1,\n  \"z\": 1,\n  \"x\": 2\n}\n";
        assert!(merge(Format::JsonConfig, base, ours, theirs).is_conflict());
        let git = line::merge_lines(base, ours, theirs, &line::Labels::default());
        assert!(git.is_clean());
        let r = merge_report(tsconfig, base, ours, theirs, &o).unwrap();
        assert_eq!(r.outcome.conflicts(), 1, "{r:?}");
        assert!(r.outcome.text().contains("JSON key `x` twice"), "{r:?}");
        assert!(r.refused_clean && r.config_clash.is_none(), "{r:?}");
        assert_eq!((r.breaks, r.line_conflicts), (0, Some(0)), "{r:?}");

        // Invalid JSON on any side: the line merge. JSONC (a comment, a
        // trailing comma) goes to the JSONC merge (yonk-17ph), which is
        // still never worse than git.
        let good = [
            "{\n  \"a\": 1,\n  \"b\": 2\n}\n",
            "{\n  \"a\": 0,\n  \"b\": 2\n}\n",
            "{\n  \"a\": 1,\n  \"b\": 3\n}\n",
        ];
        for (bad, jsonc) in [
            ("{\n  // c\n  \"a\": 1,\n  \"b\": 2\n}\n", true),
            ("{\n  \"a\": 1,\n  \"b\": 2,\n}\n", true),
            ("{\n  \"a\": 1,\n", false),
        ] {
            for side in 0..3 {
                let mut v = good;
                v[side] = bad;
                let [b, ours, theirs] = v;
                let m = merge(Format::JsonConfig, b, ours, theirs);
                let r = crate::merge::merge_files_report(tsconfig, b, ours, theirs, &o).unwrap();
                if jsonc {
                    assert_ne!(m, Structured::Unsupported, "{bad:?} {side}");
                    let git = line::merge_lines(b, ours, theirs, &line::Labels::default());
                    if git.is_clean() {
                        assert!(r.outcome.conflicts() == 0, "{bad:?} {side}: {r:?}");
                    }
                    if let MergeOutcome::Clean(text) = &r.outcome {
                        // Both sides' changes are in: a from ours, b from theirs.
                        let a = if side == 1 { "\"a\": 1" } else { "\"a\": 0" };
                        let b = if side == 2 { "\"b\": 2" } else { "\"b\": 3" };
                        assert!(
                            text.contains(a) && text.contains(b),
                            "{bad:?} {side}: {text}"
                        );
                    }
                } else {
                    assert_eq!(m, Structured::Unsupported, "{bad:?}");
                    assert!(
                        matches!(r.strategy, MergeStrategy::Line(_)),
                        "{bad:?} {side}"
                    );
                    assert_eq!(r.config_clash, None, "{bad:?} {side}");
                }
            }
        }
    }

    /// Bead yonk-0s3p, flask merge `216151c8a3c0` in small: ours renames the
    /// unreleased 0.13 to 1.0 and folds 0.12.3 into it, theirs drops 0.13
    /// and releases 0.12.3. That is a real clash, and git's line merge
    /// conflicts on it too: Yonk is no worse than git here. The bench
    /// counted it as an added conflict only because flask's own
    /// `.gitattributes` says `CHANGES.rst merge=union`, which the plain-git
    /// run honours and the Yonk run overrides (see docs/BENCHMARK.md).
    #[test]
    fn changelog_release_dropped_vs_released_conflicts_like_git() {
        let dir = crate::test_support::manifest_dir()
            .join("src/structured/fixtures/changelog_rst_release_dropped_vs_released");
        let read = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap();
        let (base, ours, theirs) = (read("base"), read("ours"), read("theirs"));
        let git = line::merge_lines(&base, &ours, &theirs, &line::Labels::default());
        assert!(!git.is_clean(), "git's line merge conflicts as well");
        let r = crate::merge::merge_files_report(
            Path::new("CHANGES.rst"),
            &base,
            &ours,
            &theirs,
            &MergeOptions::default(),
        )
        .unwrap();
        assert!(r.outcome.conflicts() > 0, "{r:?}");
        assert!(r.outcome.conflicts() <= git.conflicts, "{r:?}");
        // Both sides' release headings survive, inside the conflict.
        let text = r.outcome.text();
        for want in [
            "Version 1.0\n",
            "Version 0.12.3\n",
            "Released on April 26th 2018\n",
        ] {
            assert!(text.contains(want), "{want:?} missing:\n{text}");
        }
    }

    fn with_diff(diff_algorithm: line::DiffAlgorithm) -> MergeOptions {
        MergeOptions {
            line: line::MergeOptions {
                diff_algorithm,
                ..line::MergeOptions::default()
            },
            ..MergeOptions::default()
        }
    }

    /// The changelog union lines the versions up with the caller's diff, so
    /// a file the caller's own line merge (`git merge`: histogram) merges
    /// cleanly gets exactly that result, not a union of Myers' conflict.
    #[test]
    fn changelog_merge_uses_the_callers_diff_algorithm() {
        use line::DiffAlgorithm::{Histogram, Myers};
        let path = Path::new("CHANGELOG.md");
        let lines = |alg, [b, o, t]: [&str; 3]| {
            let opts = line::MergeOptions {
                diff_algorithm: alg,
                ..line::MergeOptions::default()
            };
            line::merge_lines_with_options(b, o, t, &line::Labels::default(), &opts)
        };
        let run = |alg, [b, o, t]: [&str; 3]| {
            crate::merge::merge_files_report(path, b, o, t, &with_diff(alg)).unwrap()
        };

        let case = changelog::tests::UNION_ONLY_UNDER_MYERS;
        assert!(!lines(Myers, case).is_clean());
        let git_merge = lines(Histogram, case);
        assert!(git_merge.is_clean());
        let r = run(Histogram, case);
        assert_eq!(r.outcome, MergeOutcome::Clean(git_merge.text.clone()));
        assert!(matches!(r.strategy, MergeStrategy::Line(_)), "{r:?}");
        // `git merge` is clean here, so its text wins over the union.
        let r = run(Myers, case);
        assert_eq!(r.outcome, MergeOutcome::Clean(git_merge.text));
        assert!(r.git_text_taken, "{r:?}");

        let case = changelog::tests::UNION_ONLY_UNDER_HISTOGRAM;
        let r = run(Histogram, case);
        assert_eq!(r.strategy, MergeStrategy::Entity);
        assert!(matches!(r.outcome, MergeOutcome::Clean(_)), "{r:?}");
        let r = run(Myers, case);
        assert_eq!(r.outcome.conflicts(), lines(Myers, case).conflicts);
        assert!(r.outcome.conflicts() > 0);
    }

    /// Every changelog fixture keeps its verdict under either diff: unions
    /// stay clean, conflicts still conflict with markers.
    #[test]
    fn changelog_fixtures_hold_under_every_diff_algorithm() {
        let mut checked = 0;
        for case in fixture_dirs() {
            let read = |f: &str| std::fs::read_to_string(case.join(f)).unwrap();
            let path = read("path");
            let path = Path::new(path.trim());
            if format_for(path) != Some(Format::Changelog) {
                continue;
            }
            let (base, ours, theirs) = (read("base"), read("ours"), read("theirs"));
            for alg in [line::DiffAlgorithm::Myers, line::DiffAlgorithm::Histogram] {
                let r =
                    crate::merge::merge_files_report(path, &base, &ours, &theirs, &with_diff(alg))
                        .unwrap();
                if case.join("expect_conflict").exists() {
                    assert!(r.outcome.conflicts() > 0, "{case:?} {alg:?}: {r:?}");
                    assert!(r.outcome.text().contains("<<<<<<< ours\n"), "{case:?}");
                } else {
                    let want = MergeOutcome::Clean(read("expected"));
                    assert_eq!(r.outcome, want, "{case:?} {alg:?}");
                }
                checked += 1;
            }
        }
        assert!(checked >= 4, "{checked}");
    }

    /// yonk-xb7k: a config key clash that git's line merge resolves
    /// cleanly keeps git's result, exactly as the plain line fallback
    /// reports it (the line merge that found it clean is reused), and names
    /// the key in `config_clash`; a real conflict and a merge with no clash
    /// carry none.
    #[test]
    fn config_clash_git_merges_cleanly_is_kept_and_reported() {
        let o = MergeOptions::default();
        let git = |b, ours, theirs| {
            line::merge_lines_with_options(b, ours, theirs, &line::Labels::default(), &o.line)
        };
        let line_fallback = MergeStrategy::Line(crate::merge::FallbackReason::UnsupportedLanguage);
        // (path, base, ours, theirs, the clash key; `None`: no clash kept).
        let cases: &[(&str, &str, &str, &str, Option<&str>)] = &[
            // Strict JSON: ours moves and edits `x`, theirs deletes it; git
            // keeps ours' one copy.
            (
                "tsconfig.json",
                "{\n  \"x\": 1,\n  \"a\": 1,\n  \"m\": 1,\n  \"z\": 1\n}\n",
                "{\n  \"a\": 1,\n  \"m\": 1,\n  \"x\": 2,\n  \"z\": 1\n}\n",
                "{\n  \"a\": 1,\n  \"m\": 1,\n  \"z\": 1\n}\n",
                Some("x"),
            ),
            // JSONC (a comment): the same, but the format names no key.
            (
                "tsconfig.json",
                "{\n  // c\n  \"x\": 1,\n  \"a\": 1,\n  \"m\": 1,\n  \"z\": 1\n}\n",
                "{\n  // c\n  \"a\": 1,\n  \"m\": 1,\n  \"x\": 2,\n  \"z\": 1\n}\n",
                "{\n  // c\n  \"a\": 1,\n  \"m\": 1,\n  \"z\": 1\n}\n",
                Some(""),
            ),
            // Parallel additions: clean by key, no clash.
            (
                "tsconfig.json",
                "{\n  \"a\": 1,\n  \"m\": 1,\n  \"z\": 1\n}\n",
                "{\n  \"x\": 1,\n  \"a\": 1,\n  \"m\": 1,\n  \"z\": 1\n}\n",
                "{\n  \"a\": 1,\n  \"m\": 1,\n  \"z\": 1,\n  \"y\": 2\n}\n",
                None,
            ),
            // A real clash git conflicts on too: a conflict, no warning.
            (
                "tsconfig.json",
                "{\n  \"a\": 1,\n  \"b\": 2\n}\n",
                "{\n  \"a\": 0,\n  \"b\": 2\n}\n",
                "{\n  \"a\": 3,\n  \"b\": 2\n}\n",
                None,
            ),
        ];
        for &(path, b, ours, theirs, clash) in cases {
            let path = Path::new(path);
            let g = git(b, ours, theirs);
            let r = crate::merge::merge_files_report(path, b, ours, theirs, &o).unwrap();
            assert_eq!(r.config_clash.as_deref(), clash, "{b:?}: {r:?}");
            assert_eq!(r.config_break, None, "{b:?}: {r:?}");
            if clash.is_some() {
                assert!(g.is_clean(), "{b:?}");
                assert!(merge(Format::JsonConfig, b, ours, theirs).is_conflict());
                assert_eq!(r.outcome, MergeOutcome::Clean(g.text.clone()), "{b:?}");
                assert_eq!(r.strategy, line_fallback, "{b:?}");
                assert_eq!(r.line_conflicts, Some(0), "{b:?}");
                assert_eq!((r.breaks, r.refused_clean), (0, false), "{b:?}");
            }
            if !g.is_clean() {
                assert!(r.outcome.conflicts() > 0, "{b:?}: {r:?}");
            }
        }

        // Invalid TOML the key-level merge leaves alone: the line merge it
        // ran (no duplicate key in it) is reused, as the line fallback.
        let (b, ours, theirs) = ("a = 1\nb = [\n", "a = 2\nb = [\n", "a = 1\nb = [\nc = 3\n");
        assert_eq!(
            merge(Format::Toml, b, ours, theirs),
            Structured::Unsupported
        );
        let g = git(b, ours, theirs);
        let r = merge_report(Path::new("pyproject.toml"), b, ours, theirs, &o).unwrap();
        assert_eq!(r.outcome, MergeOutcome::Clean(g.text), "{r:?}");
        assert_eq!((r.strategy, r.config_clash), (line_fallback, None));
    }

    #[test]
    fn unsupported_and_oversized_inputs_go_to_the_caller() {
        let o = MergeOptions::default();
        assert!(merge_report(Path::new("a.jsonc"), "{}", "[]", "1", &o).is_none());
        assert!(merge_report(Path::new("package.json"), "{", "[", "1", &o).is_none());
        let tiny = MergeOptions {
            max_file_bytes: 1,
            ..MergeOptions::default()
        };
        let base = "{\n  \"a\": 1\n}\n";
        let ours = "{\n  \"a\": 1,\n  \"b\": 2\n}\n";
        let theirs = "{\n  \"c\": 3,\n  \"a\": 1\n}\n";
        assert!(merge_report(Path::new("package.json"), base, ours, theirs, &tiny).is_none());
        assert!(merge_report(Path::new("package.json"), base, ours, theirs, &o).is_some());
        let proto = Path::new("a.proto");
        assert!(merge_report(proto, base, ours, theirs, &tiny).is_none());
        assert!(merge_report(proto, base, ours, theirs, &o).is_some());
    }

    #[test]
    fn named_files_by_extension() {
        let cases = [
            ("a.proto", Some(NamedFile::Proto)),
            ("api/v1/a.proto", Some(NamedFile::Proto)),
            ("a.graphql", Some(NamedFile::Graphql)),
            ("a.gql", Some(NamedFile::Graphql)),
            ("main.tf", Some(NamedFile::Terraform)),
            ("schema.prisma", Some(NamedFile::Prisma)),
            ("a.tfvars", None),
            ("a.tf.json", None),
            ("a.proto.bak", None),
            ("a.PROTO", None),
            ("proto", None),
            (".proto", None),
            ("a.ts", None),
        ];
        for (path, want) in cases {
            let path = Path::new(path);
            assert_eq!(NamedFile::for_path(path), want, "{path:?}");
            if want.is_some() {
                let format = (want == Some(NamedFile::Prisma)).then_some(Format::PrismaFields);
                assert_eq!(format_for(path), format, "{path:?}");
            }
        }
        assert_eq!(format_for(Path::new("a.tf.json")), Some(Format::JsonConfig));
    }

    /// Both sides add `n` at opposite ends of a block: clean for git.
    const ADDED_TWICE: [&str; 3] = [
        "T {\n  a\n  b\n  c\n}\n",
        "T {\n  n 1\n  a\n  b\n  c\n}\n",
        "T {\n  a\n  b\n  c\n  n 2\n}\n",
    ];
    /// Both sides change the same line.
    const CLASH: [&str; 3] = ["T {\n  a\n}\n", "T {\n  b\n}\n", "T {\n  c\n}\n"];

    /// The checks of these files are empty: the result is git's line merge,
    /// clean or in conflict, reported as the caller's line fallback would.
    #[test]
    fn named_files_merge_as_git_does() {
        let crlf = ADDED_TWICE.map(|s| s.replace('\n', "\r\n"));
        let cases = [
            ADDED_TWICE,
            CLASH,
            [&crlf[0], &crlf[1], &crlf[2]],
            ADDED_TWICE.map(str::trim_end),
            CLASH.map(str::trim_end),
            ["", "T {\n  a\n}\n", "U {\n  a\n}\n"],
        ];
        for path in ["a.proto", "a.graphql", "a.gql", "a.tf", "a.prisma"] {
            for alg in [line::DiffAlgorithm::Myers, line::DiffAlgorithm::Histogram] {
                let opts = with_diff(alg);
                for (i, [base, x, y]) in cases.into_iter().enumerate() {
                    for (ours, theirs) in [(x, y), (y, x)] {
                        let at = format!("{path} {alg:?} case {i}, ours {ours:?}");
                        let labels = line::Labels::default();
                        let git =
                            line::merge_lines_with_options(base, ours, theirs, &labels, &opts.line);
                        let r = crate::merge::merge_files_report(
                            Path::new(path),
                            base,
                            ours,
                            theirs,
                            &opts,
                        )
                        .unwrap();
                        assert_eq!(r.outcome.text(), git.text, "{at}");
                        assert_eq!(r.outcome.conflicts(), git.conflicts, "{at}");
                        assert_eq!(r.line_conflicts, Some(git.conflicts), "{at}");
                        assert_eq!(
                            r.strategy,
                            MergeStrategy::Line(FallbackReason::UnsupportedLanguage),
                            "{at}"
                        );
                        assert!(!r.refused_clean, "{at}");
                        match i {
                            0 => {
                                assert!(git.is_clean(), "{at}");
                                assert!(git.text.contains("  n 1\n"), "{at}");
                                assert!(git.text.contains("  n 2\n"), "{at}");
                            }
                            1 => assert!(!git.is_clean(), "{at}"),
                            _ => {}
                        }
                    }
                }
            }
        }
    }

    /// What a module's check does once it names a key, with a stand-in.
    #[test]
    fn a_refused_line_merge_is_a_whole_file_conflict() {
        let o = MergeOptions::default();
        let path = Path::new("a.proto");
        let [base, ours, theirs] = ADDED_TWICE;
        let r = checked_line_report(
            path,
            base,
            ours,
            theirs,
            &o,
            key_twice_label,
            |sides, merged| {
                assert_eq!(sides, ADDED_TWICE);
                assert!(merged.contains("  n 1\n") && merged.contains("  n 2\n"));
                Some("T.n".to_owned())
            },
        )
        .unwrap();
        let first = "<<<<<<< ours (yonk: git's line merge defines key `T.n` twice)";
        let labels = line::Labels {
            ours: first["<<<<<<< ".len()..].to_owned(),
            ..line::Labels::default()
        };
        let merged = whole_file_conflict(base, ours, theirs, &labels, &o.line);
        assert_eq!(merged.lines().next(), Some(first));
        let conflicts = 1;
        assert_eq!(r.outcome, MergeOutcome::Conflict { merged, conflicts });
        assert_eq!(r.strategy, MergeStrategy::Entity);
        assert_eq!(r.line_conflicts, Some(0));
        assert_eq!((r.breaks, r.refused_clean), (0, true));

        // Git's own conflict is kept, and never reaches the check.
        let [base, ours, theirs] = CLASH;
        let git =
            line::merge_lines_with_options(base, ours, theirs, &line::Labels::default(), &o.line);
        let r = checked_line_report(path, base, ours, theirs, &o, key_twice_label, |_, _| {
            panic!("checked a conflicted line merge")
        })
        .unwrap();
        assert!(git.conflicts > 0);
        assert_eq!(r.outcome.text(), git.text);
        assert_eq!(r.outcome.conflicts(), git.conflicts);
        assert!(!r.refused_clean);
    }

    #[test]
    fn whole_file_conflict_has_markers_for_each_style() {
        let labels = line::Labels::default();
        let opts = line::MergeOptions::default();
        let out = whole_file_conflict("b\n", "o\n", "t", &labels, &opts);
        assert_eq!(out, "<<<<<<< ours\no\n=======\nt\n>>>>>>> theirs\n");
        let opts = line::MergeOptions {
            style: line::ConflictStyle::Diff3,
            marker_size: 3,
            ..line::MergeOptions::default()
        };
        let out = whole_file_conflict("b\n", "o\n", "t\n", &labels, &opts);
        assert_eq!(out, "<<< ours\no\n||| base\nb\n===\nt\n>>> theirs\n");
    }
}
