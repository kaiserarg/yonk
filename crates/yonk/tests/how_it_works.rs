//! `docs/HOW_IT_WORKS.md` (bead yonk-xpq.23) stays true to the code.
//!
//! - `how_it_works_lists_fallbacks`: every variant of
//!   `yonk_core::merge::FallbackReason`, read from the source so a new
//!   variant fails this test until the doc lists it, appears in the
//!   "When Yonk falls back to git" section.
//! - `how_it_works_is_linked_and_has_diagrams`: README and ARCHITECTURE link
//!   the page, and it has Mermaid diagrams. Whether its own links resolve is
//!   checked by `docs_links.rs`, which covers every `docs/*.md`.
//! - `how_it_works_lists_structured_files`: step 2 names every structured
//!   file pattern (`yonk_core::structured::ATTR_PATTERNS`).
//! - `how_it_works_explains_moved_leading_comments`: step 3 and the
//!   `Ambiguous` fallback say the line merge decides when one side drops a
//!   leading comment the other moves.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::PathBuf;

fn repo_root() -> PathBuf {
    test_support::manifest_dir().join("../..")
}

fn read(rel: &str) -> String {
    std::fs::read_to_string(repo_root().join(rel)).unwrap_or_else(|e| panic!("reading {rel}: {e}"))
}

/// Variant names of `pub enum <name> { ... }` in Rust source: identifiers
/// that start a line inside the braces (doc comments and attributes skipped).
fn enum_variants(src: &str, name: &str) -> Vec<String> {
    let header = format!("pub enum {name} {{");
    let start = src
        .find(&header)
        .unwrap_or_else(|| panic!("no `{header}` in source"));
    let body = &src[start + header.len()..];
    let end = body.find("\n}").expect("enum end");
    body[..end]
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("//") && !l.starts_with('#'))
        .filter_map(|l| {
            let ident: String = l
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            (!ident.is_empty() && ident.chars().next().is_some_and(char::is_uppercase))
                .then_some(ident)
        })
        .collect()
}

/// The text of a `## <title>` section, up to the next `## ` heading.
fn section<'a>(md: &'a str, title: &str) -> &'a str {
    let header = format!("\n## {title}\n");
    let start = md
        .find(&header)
        .unwrap_or_else(|| panic!("no section {title:?}"));
    let rest = &md[start + header.len()..];
    let end = rest.find("\n## ").unwrap_or(rest.len());
    &rest[..end]
}

#[test]
fn how_it_works_lists_fallbacks() {
    let variants = enum_variants(&read("crates/yonk-core/src/merge.rs"), "FallbackReason");
    assert!(
        variants.len() >= 6,
        "expected at least 6 fallback reasons, parsed {variants:?}"
    );
    let doc = read("docs/HOW_IT_WORKS.md");
    let fallbacks = section(&doc, "When Yonk falls back to git");
    let missing: Vec<&String> = variants
        .iter()
        .filter(|v| !fallbacks.contains(&format!("`{v}`")))
        .collect();
    assert!(
        missing.is_empty(),
        "docs/HOW_IT_WORKS.md \"When Yonk falls back to git\" does not list: {missing:?}"
    );
}

#[test]
fn how_it_works_is_linked_and_has_diagrams() {
    assert!(
        read("README.md").contains("](docs/HOW_IT_WORKS.md)"),
        "README.md does not link docs/HOW_IT_WORKS.md"
    );
    assert!(
        read("docs/ARCHITECTURE.md").contains("](HOW_IT_WORKS.md)"),
        "docs/ARCHITECTURE.md does not link HOW_IT_WORKS.md"
    );
    let doc = read("docs/HOW_IT_WORKS.md");
    assert!(
        doc.matches("```mermaid").count() >= 2,
        "expected Mermaid diagrams in docs/HOW_IT_WORKS.md"
    );
    for topic in [
        "Parse each version once",
        "Match entities",
        "Merge entity by entity",
        "Structured drivers",
        "Validate before writing",
        "Never worse than git",
        "Semantic checks",
    ] {
        assert!(doc.contains(topic), "docs/HOW_IT_WORKS.md lacks {topic:?}");
    }
    assert!(
        doc.contains("](BENCHMARK.md"),
        "docs/HOW_IT_WORKS.md must cite the benchmark"
    );
}

#[test]
fn enum_variants_parser() {
    let src = "pub enum E {\n    /// doc\n    A,\n    #[x]\n    B(u8),\n    C { x: u8 },\n}\n";
    assert_eq!(enum_variants(src, "E"), ["A", "B", "C"]);
    let md = "# T\n\n## One\nx\n## Two\ny\n";
    assert_eq!(section(md, "One"), "x");
    assert_eq!(section(md, "Two"), "y\n");
}

/// The text of a `### <title>` step, up to the next heading.
fn step<'a>(md: &'a str, title: &str) -> &'a str {
    let header = format!("\n### {title}\n");
    let start = md
        .find(&header)
        .unwrap_or_else(|| panic!("no step {title:?}"));
    let rest = &md[start + header.len()..];
    let end = rest.find("\n#").unwrap_or(rest.len());
    &rest[..end]
}

/// Patterns `yonk setup` routes that docs/HOW_IT_WORKS.md does not name yet
/// (yonk-cw5k9.15 and yonk-cw5k9.76 could not change the docs). Remove this
/// list once step 2 names them.
const NOT_IN_THE_DOC_YET: [&str; 6] = [
    "*.txt",
    "*.prisma",
    ".env.example",
    "*.yml",
    "*.yaml",
    "go.work.sum",
];

/// yonk-h6ve: the structured-driver step names every file `yonk setup`
/// routes to a structured merge (`pom.xml` and `*.csproj` included), and
/// links the module that merges them.
#[test]
fn how_it_works_lists_structured_files() {
    let doc = read("docs/HOW_IT_WORKS.md");
    let drivers = step(
        &doc,
        "2. Structured drivers for lockfiles, manifests and changelogs",
    );
    let missing: Vec<&&str> = yonk_core::structured::ATTR_PATTERNS
        .iter()
        .filter(|p| !NOT_IN_THE_DOC_YET.contains(p))
        .filter(|p| !drivers.contains(&format!("`{p}`")))
        .collect();
    assert!(
        missing.is_empty(),
        "docs/HOW_IT_WORKS.md step 2 does not name: {missing:?}"
    );
    for module in ["xml_deps.rs", "go_mod.rs", "line_set.rs", "gha_pins.rs"] {
        assert!(
            drivers.contains(&format!("structured/{module})")),
            "step 2 does not link {module}"
        );
    }
}

/// yonk-2r10w: the page says the line merge decides when one side drops a
/// leading comment that the other moves within the file header, and names
/// the function that finds the case, which must still exist.
#[test]
fn how_it_works_explains_moved_leading_comments() {
    let doc = read("docs/HOW_IT_WORKS.md");
    let parse = step(&doc, "3. Parse each version once");
    for phrase in ["leading comment", "`moved_in_header`"] {
        assert!(parse.contains(phrase), "step 3 lacks {phrase:?}");
    }
    assert!(
        read("crates/yonk-core/src/merge/comments.rs").contains("fn moved_in_header("),
        "merge/comments.rs has no `moved_in_header`; update step 3 of docs/HOW_IT_WORKS.md"
    );
    let row = section(&doc, "When Yonk falls back to git")
        .lines()
        .find(|l| l.starts_with("| `Ambiguous` |"))
        .expect("no `Ambiguous` row in the fallback table");
    assert!(
        row.contains("leading comment"),
        "the `Ambiguous` row does not mention a moved leading comment: {row}"
    );
}
