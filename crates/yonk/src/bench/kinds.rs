//! File kinds for `yonk bench`: where Yonk removes and adds conflicts, per
//! kind of file (code, lockfile, changelog, config, docs, generated, other). The first
//! benchmark found most conflicted files were lockfiles, changelogs and
//! config, not code, so the report breaks the counts down by kind.
//!
//! A path is classified by its file name, with the same rules `yonk setup`
//! and the structured drivers route on: the structured formats
//! ([`yonk_core::structured::format_for`]: lockfiles, manifests, `go.sum`,
//! changelog globs) first, then the registered language packs
//! ([`yonk_core::Language::from_path`]), then fixed lists of well-known
//! names and extensions for the files Yonk merges line by line.

use serde_json::{json, Map, Value};
use yonk_core::structured::{self, Format};

use super::replay::MergeRecord;

/// The kind of a file, for the per-kind breakdown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// Source code: a registered language pack, or a well-known source extension.
    Code,
    /// A dependency lockfile (`package-lock.json`, `go.sum`, `Cargo.lock`, ...).
    Lockfile,
    /// A changelog (`CHANGELOG.md`, `History.md`, `NEWS`, ...).
    Changelog,
    /// Configuration and manifests (`package.json`, `go.mod`, `*.yaml`, ...).
    Config,
    /// Prose documentation (`README.md`, `*.rst`, `LICENSE`, ...).
    Docs,
    /// Built output (`dist/`, `*.min.js`, `*.bundle.js`, a top-level bundle
    /// next to its `.min.js`), not source.
    Generated,
    /// Anything else.
    Other,
}

impl Kind {
    /// Every kind, in report order.
    pub const ALL: [Kind; 7] = [
        Kind::Code,
        Kind::Lockfile,
        Kind::Changelog,
        Kind::Config,
        Kind::Docs,
        Kind::Generated,
        Kind::Other,
    ];

    /// The number of kinds.
    pub const COUNT: usize = Kind::ALL.len();

    /// The lower-case label used in the report and the JSON (`"lockfile"`).
    pub fn label(self) -> &'static str {
        match self {
            Kind::Code => "code",
            Kind::Lockfile => "lockfile",
            Kind::Changelog => "changelog",
            Kind::Config => "config",
            Kind::Docs => "docs",
            Kind::Generated => "generated",
            Kind::Other => "other",
        }
    }

    fn index(self) -> usize {
        self as usize
    }
}

/// Lockfiles with no structured driver (yet), by exact file name.
const EXTRA_LOCKFILES: &[&str] = &[
    "pnpm-lock.yaml",
    "bun.lockb",
    "bun.lock",
    "Gemfile.lock",
    "composer.lock",
    "Pipfile.lock",
    "pdm.lock",
    "flake.lock",
    "mix.lock",
    "pubspec.lock",
    "Podfile.lock",
    "Package.resolved",
    "packages.lock.json",
    "go.work.sum",
    "gradle.lockfile",
];

/// Source extensions without a language pack: merged line by line, but
/// still code.
const CODE_EXTENSIONS: &[&str] = &[
    "c", "h", "cc", "cpp", "cxx", "hh", "hpp", "hxx", "cs", "fs", "rb", "php", "swift", "kt",
    "kts", "scala", "groovy", "sh", "bash", "zsh", "fish", "ps1", "lua", "m", "mm", "dart", "ex",
    "exs", "erl", "hrl", "hs", "ml", "mli", "clj", "cljs", "elm", "zig", "nim", "jl", "r", "pl",
    "pm", "vue", "svelte", "astro", "sql", "css", "scss", "sass", "less", "html", "htm", "proto",
    "graphql", "gql", "sol", "v", "vhd", "tf",
];

/// Configuration extensions.
const CONFIG_EXTENSIONS: &[&str] = &[
    "json",
    "jsonc",
    "json5",
    "yaml",
    "yml",
    "toml",
    "ini",
    "cfg",
    "conf",
    "config",
    "xml",
    "properties",
    "plist",
    "env",
    "editorconfig",
    "gradle",
    "csproj",
    "fsproj",
    "vbproj",
    "props",
    "targets",
    "sln",
    "mod",
    "work",
];

/// Configuration and build files by exact name (no telling extension).
const CONFIG_NAMES: &[&str] = &[
    "Makefile",
    "GNUmakefile",
    "makefile",
    "Dockerfile",
    "Containerfile",
    "Procfile",
    "Gemfile",
    "Pipfile",
    "Rakefile",
    "Vagrantfile",
    "Brewfile",
    "CODEOWNERS",
    "MANIFEST.in",
    "BUILD",
    "BUILD.bazel",
    "WORKSPACE",
    "go.work",
    ".env.example",
];

/// Documentation extensions.
const DOC_EXTENSIONS: &[&str] = &[
    "md", "markdown", "mdx", "rst", "txt", "adoc", "asciidoc", "org", "tex", "rdoc", "pod",
];

/// Documentation by file stem, any case, with or without an extension.
const DOC_STEMS: &[&str] = &[
    "readme",
    "license",
    "licence",
    "copying",
    "authors",
    "contributors",
    "contributing",
    "notice",
    "security",
    "code_of_conduct",
    "maintainers",
];

/// HTML extensions that count as docs under a docs or samples directory.
const HTML_EXTENSIONS: &[&str] = &["html", "htm"];

/// Directory names whose HTML files are documentation or samples.
const DOC_DIRS: &[&str] = &["doc", "docs", "sample", "samples"];

/// Is any directory of `path` (not its file name) a docs or samples
/// directory, any case?
fn in_docs_dir(path: &str) -> bool {
    path.rsplit_once('/').is_some_and(|(dirs, _)| {
        dirs.split('/')
            .any(|d| DOC_DIRS.iter().any(|n| d.eq_ignore_ascii_case(n)))
    })
}

/// Is `path` built output by its path alone: under a directory named exactly
/// `dist`, or a minified or bundled file name?
fn generated_by_path(path: &str) -> bool {
    let (dirs, name) = path.rsplit_once('/').unwrap_or(("", path));
    if dirs.split('/').any(|d| d == "dist") {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    [".min.js", ".min.mjs", ".min.cjs", ".min.css", ".bundle.js"]
        .iter()
        .any(|suffix| lower.ends_with(suffix))
}

/// Like [`classify`], but a top-level bundle (`Chart.js`) is Generated when
/// its minified sibling (`Chart.min.js`, same directory) is among the
/// conflicted files of `record`.
pub fn classify_in(path: &str, record: &MergeRecord) -> Kind {
    let kind = classify(path);
    if kind != Kind::Code {
        return kind;
    }
    let (dir, name) = path.rsplit_once('/').map_or(("", path), |(d, n)| (d, n));
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return kind;
    };
    if !matches!(ext, "js" | "mjs" | "cjs") || stem.is_empty() {
        return kind;
    }
    let sibling = if dir.is_empty() {
        format!("{stem}.min.{ext}")
    } else {
        format!("{dir}/{stem}.min.{ext}")
    };
    let has = |files: &[String]| files.contains(&sibling);
    if has(&record.git_conflicted_files) || has(&record.yonk_conflicted_files) {
        Kind::Generated
    } else {
        kind
    }
}

/// The kind of the file at `path` (a repository-relative path, `/`
/// separated, as git prints it), from its file name alone.
pub fn classify(path: &str) -> Kind {
    let name = path.rsplit('/').next().unwrap_or(path);
    if name.is_empty() {
        return Kind::Other;
    }
    // The whole path: `requirements/dev.txt` is a requirements file by its
    // directory (`structured::ATTR_PATH_PATTERNS`).
    match structured::format_for(std::path::Path::new(path)) {
        Some(Format::Changelog) => return Kind::Changelog,
        // `package.json` (the lockfiles are `Format::NpmLock`).
        Some(Format::Json) => return Kind::Config,
        // `tsconfig.json`, `.eslintrc.json` (not `packages.lock.json`).
        Some(Format::JsonConfig) => return Kind::Config,
        // `pyproject.toml`, `Cargo.toml` (the lockfiles are `TomlLock`).
        Some(Format::Toml) => return Kind::Config,
        Some(Format::GoMod) => return Kind::Config,
        Some(Format::Markdown) => return Kind::Docs,
        Some(Format::LineSet(_)) => return Kind::Config,
        // `pom.xml`, `*.csproj`: build manifests, not lockfiles.
        Some(Format::XmlDeps) => return Kind::Config,
        // Workflows and `action.yml`.
        Some(Format::GhaPins) => return Kind::Config,
        // Docker Compose files.
        Some(Format::YamlConfig) => return Kind::Config,
        Some(Format::PreCommit) => return Kind::Config,
        // Listed, not `Some(_)`: a new format must pick its kind here.
        Some(
            Format::NpmLock
            | Format::PnpmLock
            | Format::GoSum
            | Format::TomlLock(_)
            | Format::YarnLock
            | Format::BunLock,
        ) => return Kind::Lockfile,
        // `*.prisma`: schemas.
        Some(Format::PrismaFields) => return Kind::Config,
        // Any `*.txt` or YAML file: its name decides below.
        Some(Format::HeadedList | Format::YamlSideBySide) | None => {}
    }
    if EXTRA_LOCKFILES.contains(&name) {
        return Kind::Lockfile;
    }
    if generated_by_path(path) {
        return Kind::Generated;
    }
    if yonk_core::Language::from_path(std::path::Path::new(name)).is_some() {
        return Kind::Code;
    }
    if CONFIG_NAMES.contains(&name) || name.starts_with("Dockerfile.") {
        return Kind::Config;
    }
    let lower = name.to_ascii_lowercase();
    // `requirements.txt`, `requirements-dev.txt`: pip config, not prose.
    if lower.starts_with("requirements") && lower.ends_with(".txt") {
        return Kind::Config;
    }
    let (stem, ext) = match lower.rsplit_once('.') {
        // `.gitignore`, `.npmrc`: a dotfile, no extension.
        Some(("", _)) => (lower.as_str(), ""),
        Some((s, e)) => (s, e),
        None => (lower.as_str(), ""),
    };
    if ext.is_empty() && stem.starts_with('.') {
        // Dotfiles are tool configuration (`.gitignore`, `.eslintrc`).
        return Kind::Config;
    }
    if DOC_STEMS.contains(&stem) && (ext.is_empty() || DOC_EXTENSIONS.contains(&ext)) {
        return Kind::Docs;
    }
    if ext == "lock" {
        // `*.lock` names are lockfiles (`Gemfile.lock`, `deps.lock`).
        Kind::Lockfile
    } else if HTML_EXTENSIONS.contains(&ext) && in_docs_dir(path) {
        // `samples/bar.html`, `docs/index.html`: example pages, not code.
        Kind::Docs
    } else if CODE_EXTENSIONS.contains(&ext) {
        Kind::Code
    } else if CONFIG_EXTENSIONS.contains(&ext) {
        Kind::Config
    } else if DOC_EXTENSIONS.contains(&ext) {
        Kind::Docs
    } else {
        Kind::Other
    }
}

/// Conflicted files of one kind, summed over a run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KindCounts {
    /// Files plain git left conflicted.
    pub git_conflicts: usize,
    /// Of those, files Yonk merged cleanly.
    pub removed: usize,
    /// Files Yonk left conflicted that plain git merged cleanly, minus the
    /// caught breaks (`MergeRecord::caught_break_files`).
    pub added: usize,
}

/// Per-kind counts over `records`, indexed in [`Kind::ALL`] order.
pub fn by_kind(records: &[MergeRecord]) -> [KindCounts; Kind::COUNT] {
    let mut counts = [KindCounts::default(); Kind::COUNT];
    for r in records {
        for f in &r.git_conflicted_files {
            let c = &mut counts[classify_in(f, r).index()];
            c.git_conflicts += 1;
            if !r.yonk_conflicted_files.contains(f) {
                c.removed += 1;
            }
        }
        for f in &r.yonk_conflicted_files {
            if !r.git_conflicted_files.contains(f) && !r.caught_break_files.contains(f) {
                counts[classify_in(f, r).index()].added += 1;
            }
        }
    }
    counts
}

/// The `by_kind` JSON object: every kind, in [`Kind::ALL`] order, as
/// `{git_conflicts, removed, added}`.
pub fn to_json(counts: &[KindCounts; Kind::COUNT]) -> Value {
    let mut map = Map::new();
    for (kind, c) in Kind::ALL.iter().zip(counts) {
        map.insert(
            kind.label().to_owned(),
            json!({
                "git_conflicts": c.git_conflicts,
                "removed": c.removed,
                "added": c.added,
            }),
        );
    }
    Value::Object(map)
}

/// The file a conflicted path counts under in `by_file` (bead yonk-clig):
/// its file name (`package.json`, `go.mod`, `.gitignore`), except that every
/// GitHub Actions workflow counts as one file, `.github/workflows/*`, so
/// CI YAML can be told apart from other config without one row per workflow.
pub fn file_group(path: &str) -> &str {
    const WORKFLOWS: &str = ".github/workflows/";
    let in_workflows = path.find(WORKFLOWS).is_some_and(|i| {
        (i == 0 || path.as_bytes()[i - 1] == b'/') && path.len() > i + WORKFLOWS.len()
    });
    if in_workflows {
        return ".github/workflows/*";
    }
    match path.rsplit('/').next() {
        Some(name) if !name.is_empty() => name,
        _ => path,
    }
}

/// Per-kind, per-file counts over `records`, indexed in [`Kind::ALL`]
/// order: each kind's files ([`file_group`]) with their counts, counted
/// exactly like [`by_kind`] (so each kind's rows sum to its `by_kind`
/// entry), most git conflicts first, then by name.
pub fn by_file(records: &[MergeRecord]) -> [Vec<(String, KindCounts)>; Kind::COUNT] {
    use std::collections::BTreeMap;
    let mut maps: [BTreeMap<&str, KindCounts>; Kind::COUNT] = Default::default();
    for r in records {
        for f in &r.git_conflicted_files {
            let c = maps[classify_in(f, r).index()]
                .entry(file_group(f))
                .or_default();
            c.git_conflicts += 1;
            if !r.yonk_conflicted_files.contains(f) {
                c.removed += 1;
            }
        }
        for f in &r.yonk_conflicted_files {
            if !r.git_conflicted_files.contains(f) && !r.caught_break_files.contains(f) {
                maps[classify_in(f, r).index()]
                    .entry(file_group(f))
                    .or_default()
                    .added += 1;
            }
        }
    }
    maps.map(|m| {
        let mut rows: Vec<(String, KindCounts)> =
            m.into_iter().map(|(k, c)| (k.to_owned(), c)).collect();
        // Stable sort: ties keep the map's name order.
        rows.sort_by_key(|(_, c)| std::cmp::Reverse(c.git_conflicts));
        rows
    })
}

/// The `by_file` JSON object: every kind, in [`Kind::ALL`] order, as an
/// array of `{file, git_conflicts, removed, added}` (see [`by_file`]).
pub fn by_file_to_json(rows: &[Vec<(String, KindCounts)>; Kind::COUNT]) -> Value {
    let mut map = Map::new();
    for (kind, files) in Kind::ALL.iter().zip(rows) {
        let files: Vec<Value> = files
            .iter()
            .map(|(file, c)| {
                json!({
                    "file": file,
                    "git_conflicts": c.git_conflicts,
                    "removed": c.removed,
                    "added": c.added,
                })
            })
            .collect();
        map.insert(kind.label().to_owned(), Value::Array(files));
    }
    Value::Object(map)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_paths() {
        let cases = [
            // Lockfiles: the structured drivers' names, then the others.
            ("package-lock.json", Kind::Lockfile),
            ("web/npm-shrinkwrap.json", Kind::Lockfile),
            ("go.sum", Kind::Lockfile),
            ("Cargo.lock", Kind::Lockfile),
            ("py/uv.lock", Kind::Lockfile),
            ("poetry.lock", Kind::Lockfile),
            ("yarn.lock", Kind::Lockfile),
            ("pnpm-lock.yaml", Kind::Lockfile),
            ("Gemfile.lock", Kind::Lockfile),
            ("composer.lock", Kind::Lockfile),
            ("tools/deps.lock", Kind::Lockfile),
            // Changelogs: the changelog globs, in any directory.
            ("CHANGELOG.md", Kind::Changelog),
            ("docs/History.md", Kind::Changelog),
            ("CHANGES.rst", Kind::Changelog),
            ("NEWS", Kind::Changelog),
            ("changelog-1.x.md", Kind::Changelog),
            // Config and manifests.
            ("package.json", Kind::Config),
            ("go.mod", Kind::Config),
            ("config.yaml", Kind::Config),
            (".github/workflows/ci.yml", Kind::Config),
            ("Cargo.toml", Kind::Config),
            ("tsconfig.json", Kind::Config),
            ("setup.cfg", Kind::Config),
            (".gitignore", Kind::Config),
            ("Dockerfile", Kind::Config),
            ("Makefile", Kind::Config),
            ("requirements-dev.txt", Kind::Config),
            ("requirements/dev.txt", Kind::Config),
            ("svc/constraints/pins.in", Kind::Config),
            // `Format::XmlDeps`: build manifests, not lockfiles.
            ("pom.xml", Kind::Config),
            ("svc/pom.xml", Kind::Config),
            ("src/App/App.csproj", Kind::Config),
            // Code: the language packs, then other source extensions.
            ("src/a.ts", Kind::Code),
            ("web/App.tsx", Kind::Code),
            ("lib/index.js", Kind::Code),
            ("pkg/server.go", Kind::Code),
            ("tool/main.py", Kind::Code),
            ("crates/x/src/lib.rs", Kind::Code),
            ("src/Main.java", Kind::Code),
            ("native/x.c", Kind::Code),
            ("app/models/user.rb", Kind::Code),
            ("styles/site.scss", Kind::Code),
            // Docs.
            ("README.md", Kind::Docs),
            ("README", Kind::Docs),
            ("LICENSE", Kind::Docs),
            ("docs/guide.rst", Kind::Docs),
            ("notes.txt", Kind::Docs),
            ("CONTRIBUTING.md", Kind::Docs),
            // HTML under a docs or samples directory (Chart.js `samples/`).
            ("docs/samples/x.html", Kind::Docs),
            ("samples/bar.html", Kind::Docs),
            ("site/Docs/index.htm", Kind::Docs),
            // Elsewhere, HTML is still code; a dir named like a file is not.
            ("src/index.html", Kind::Code),
            ("index.html", Kind::Code),
            ("samples.html", Kind::Code),
            // Generated output; look-alikes stay as they were.
            ("dist/chart.js", Kind::Generated),
            ("packages/x/dist/index.mjs", Kind::Generated),
            ("Chart.min.js", Kind::Generated),
            ("vendor/app.bundle.js", Kind::Generated),
            ("a.min.css", Kind::Generated),
            ("src/dist.ts", Kind::Code),
            ("distribution/a.js", Kind::Code),
            ("index.js", Kind::Code),
            ("build/x.js", Kind::Code),
            ("dist/package.json", Kind::Config),
            // Other.
            ("assets/logo.png", Kind::Other),
            ("data.bin", Kind::Other),
            ("weird", Kind::Other),
            ("", Kind::Other),
            ("dir/", Kind::Other),
        ];
        assert!(cases.len() >= 20);
        for (path, kind) in cases {
            assert_eq!(classify(path), kind, "{path:?}");
        }
    }

    #[test]
    fn docs_samples_html_is_docs() {
        // Chart.js: `samples/*.html` were reported as unsupported "other".
        assert_eq!(classify("docs/samples/x.html"), Kind::Docs);
        assert_ne!(classify("docs/samples/x.html"), Kind::Other);
    }

    #[test]
    fn every_structured_pattern_is_a_lockfile_changelog_or_config() {
        for name in structured::ATTR_PATTERNS {
            assert_ne!(classify(name), Kind::Other, "{name}");
            assert_ne!(classify(name), Kind::Code, "{name}");
        }
        for glob in structured::changelog::ATTR_PATTERNS {
            assert_eq!(classify(&glob.replace('*', ".md")), Kind::Changelog);
        }
        for lang in yonk_core::Language::all() {
            for ext in lang.extensions() {
                assert_eq!(classify(&format!("a.{ext}")), Kind::Code, "{ext}");
            }
        }
    }

    #[test]
    fn labels_follow_report_order() {
        let labels: Vec<_> = Kind::ALL.iter().map(|k| k.label()).collect();
        assert_eq!(
            labels,
            [
                "code",
                "lockfile",
                "changelog",
                "config",
                "docs",
                "generated",
                "other"
            ]
        );
        for (i, k) in Kind::ALL.iter().enumerate() {
            assert_eq!(k.index(), i);
        }
    }

    #[test]
    fn sibling_min_marks_bundle_generated() {
        let r = record(&["Chart.js", "Chart.min.js", "src/core.js"], &[], &[]);
        let k = by_kind(std::slice::from_ref(&r));
        assert_eq!(k[Kind::Generated.index()].git_conflicts, 2);
        assert_eq!(k[Kind::Code.index()].git_conflicts, 1);
        let r = record(&["Chart.js", "src/core.js"], &[], &[]);
        let k = by_kind(&[r]);
        assert_eq!(k[Kind::Generated.index()].git_conflicts, 0);
        assert_eq!(k[Kind::Code.index()].git_conflicts, 2);
        let r = record(&["Chart.js", "lib/Chart.min.js"], &[], &[]);
        assert_eq!(classify_in("Chart.js", &r), Kind::Code);
        let r = record(&[], &["lib/a.js", "lib/a.min.js"], &[]);
        assert_eq!(classify_in("lib/a.js", &r), Kind::Generated);
    }

    #[test]
    fn file_groups() {
        let cases = [
            ("package.json", "package.json"),
            ("packages/core/package.json", "package.json"),
            ("go.mod", "go.mod"),
            (".github/workflows/ci.yml", ".github/workflows/*"),
            (".github/workflows/release.yaml", ".github/workflows/*"),
            ("sub/.github/workflows/ci.yml", ".github/workflows/*"),
            (".github/dependabot.yml", "dependabot.yml"),
            ("x.github/workflows/ci.yml", "ci.yml"),
            (".github/workflows/", ".github/workflows/"),
            (".gitignore", ".gitignore"),
            ("dir/", "dir/"),
            ("", ""),
        ];
        for (path, group) in cases {
            assert_eq!(file_group(path), group, "{path:?}");
        }
    }

    fn record(git: &[&str], yonk: &[&str], caught: &[&str]) -> MergeRecord {
        let v = |xs: &[&str]| xs.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        MergeRecord {
            git_conflicted_files: v(git),
            yonk_conflicted_files: v(yonk),
            caught_break_files: v(caught),
            commit: String::new(),
            clean_diffs: Vec::new(),
            yonk_matches_human: None,
            validation_rejected: 0,
            removed_vs_human: Vec::new(),
            refused_clean_files: Vec::new(),
        }
    }

    #[test]
    fn by_file_splits_each_kind_and_sums_to_by_kind() {
        let records = [
            record(
                &[".github/workflows/ci.yml", "package.json", "go.mod", "a.ts"],
                &[".github/workflows/ci.yml", "go.mod", "a.ts"],
                &[],
            ),
            record(
                &[".github/workflows/test.yml", "web/package.json"],
                &[
                    ".github/workflows/test.yml",
                    "web/package.json",
                    "tsconfig.json",
                    "b.go",
                ],
                &["b.go"],
            ),
        ];
        let files = by_file(&records);
        let config = &files[Kind::Config.index()];
        let row = |name: &str| config.iter().find(|(f, _)| f == name).map(|(_, c)| *c);
        let c = |git_conflicts, removed, added| KindCounts {
            git_conflicts,
            removed,
            added,
        };
        assert_eq!(row(".github/workflows/*"), Some(c(2, 0, 0)));
        assert_eq!(row("package.json"), Some(c(2, 1, 0)));
        assert_eq!(row("go.mod"), Some(c(1, 0, 0)));
        assert_eq!(row("tsconfig.json"), Some(c(0, 0, 1)));
        // Most git conflicts first; ties by name.
        let order: Vec<&str> = config.iter().map(|(f, _)| f.as_str()).collect();
        assert_eq!(
            order,
            [
                ".github/workflows/*",
                "package.json",
                "go.mod",
                "tsconfig.json"
            ]
        );
        // The caught break is not counted as added.
        assert_eq!(
            files[Kind::Code.index()],
            vec![("a.ts".to_owned(), c(1, 0, 0))]
        );
        // Every kind's rows sum to its by_kind counts.
        let kinds = by_kind(&records);
        for (rows, want) in files.iter().zip(&kinds) {
            let mut sum = KindCounts::default();
            for (_, r) in rows {
                sum.git_conflicts += r.git_conflicts;
                sum.removed += r.removed;
                sum.added += r.added;
            }
            assert_eq!(sum, *want);
        }
        let json = by_file_to_json(&files);
        let keys: Vec<&str> = json
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            keys,
            [
                "code",
                "lockfile",
                "changelog",
                "config",
                "docs",
                "generated",
                "other"
            ]
        );
        assert_eq!(
            json["config"][0],
            serde_json::json!({"file": ".github/workflows/*", "git_conflicts": 2, "removed": 0, "added": 0})
        );
        assert_eq!(json["lockfile"], serde_json::json!([]));
    }
}
