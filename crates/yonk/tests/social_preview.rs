//! Social preview card (`docs/social/`).
//!
//! - `social_preview_svg_dimensions`: the SVG is 1280x640 (GitHub's social
//!   preview and Open Graph size) and has the `{{HEADLINE}}` placeholder that
//!   `docs/social/render.sh` fills from `docs/BENCHMARK.md`.
//! - `social_preview_fetches_nothing`: no external fonts, images or styles.
//! - `benchmark_has_headline_row`: `docs/BENCHMARK.md` still has the
//!   `**Total**` row with "Merges" and "Added" columns that render.sh reads.
//!
//! No network access.

#[path = "../src/test_support.rs"]
mod test_support;

const PLACEHOLDER: &str = "{{HEADLINE}}";

fn read(rel: &str) -> String {
    let path = test_support::manifest_dir().join("../..").join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("reading {rel}: {e}"))
}

/// The attributes of the root `<svg ...>` start tag, as (name, value).
fn root_attrs(svg: &str) -> Vec<(String, String)> {
    let start = svg.find("<svg").expect("no <svg> element");
    let tag = &svg[start + 4..];
    let end = tag.find('>').expect("unterminated <svg> tag");
    let mut rest = tag[..end].trim_end_matches('/');
    let mut attrs = Vec::new();
    while let Some(eq) = rest.find('=') {
        let name = rest[..eq].trim().to_string();
        let after = rest[eq + 1..].trim_start();
        let quote = after.chars().next().expect("attribute without value");
        assert!(quote == '"' || quote == '\'', "unquoted attribute {name}");
        let close = after[1..]
            .find(quote)
            .expect("unterminated attribute value");
        attrs.push((name, after[1..1 + close].to_string()));
        rest = &after[close + 2..];
    }
    attrs
}

fn attr<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| v.as_str())
}

#[test]
fn social_preview_svg_dimensions() {
    let svg = read("docs/social/social-preview.svg");
    let attrs = root_attrs(&svg);
    assert_eq!(attr(&attrs, "width"), Some("1280"));
    assert_eq!(attr(&attrs, "height"), Some("640"));
    assert_eq!(attr(&attrs, "viewBox"), Some("0 0 1280 640"));
    assert_eq!(
        attr(&attrs, "xmlns"),
        Some("http://www.w3.org/2000/svg"),
        "rasterizers need the SVG namespace"
    );
    // Exactly one placeholder outside the comment, inside a <text> element.
    let body = match (svg.find("<!--"), svg.find("-->")) {
        (Some(a), Some(b)) if a < b => format!("{}{}", &svg[..a], &svg[b + 3..]),
        _ => svg.clone(),
    };
    assert_eq!(
        body.matches(PLACEHOLDER).count(),
        1,
        "one {PLACEHOLDER} expected"
    );
    let at = body.find(PLACEHOLDER).unwrap_or(0);
    let open = body[..at].rfind('<').unwrap_or(0);
    assert!(
        body[open..].starts_with("<text"),
        "{PLACEHOLDER} must be the content of a <text> element"
    );
    assert!(
        svg.contains("Yonk") || svg.contains("yonk"),
        "the card names Yonk"
    );
}

#[test]
fn social_preview_fetches_nothing() {
    let svg = read("docs/social/social-preview.svg");
    for bad in [
        "@import",
        "@font-face",
        "href=\"http",
        "href='http",
        "url(http",
        "<image",
    ] {
        assert!(
            !svg.contains(bad),
            "social-preview.svg must not use `{bad}`"
        );
    }
}

#[test]
fn benchmark_has_headline_row() {
    let bench = read("docs/BENCHMARK.md");
    let mut header: Option<Vec<String>> = None;
    for line in bench.lines() {
        let cells: Vec<String> = line
            .trim()
            .trim_matches('|')
            .split('|')
            .map(|c| c.trim().replace(['*', '`'], ""))
            .collect();
        if !line.starts_with('|') {
            continue;
        }
        if cells.iter().any(|c| c == "Merges") && cells.iter().any(|c| c.contains("Added")) {
            header = Some(cells);
        } else if cells.first().map(String::as_str) == Some("Total") {
            let h = header
                .as_ref()
                .expect("Total row before a header with Merges and Added");
            let m = h.iter().position(|c| c == "Merges").unwrap_or(0);
            let a = h.iter().position(|c| c.contains("Added")).unwrap_or(0);
            for i in [m, a] {
                let v = cells.get(i).map(String::as_str).unwrap_or("");
                assert!(
                    !v.is_empty() && v.chars().all(|c| c.is_ascii_digit() || c == ','),
                    "Total row cell {i} is not a number: {v:?}"
                );
            }
            return;
        }
    }
    panic!("docs/BENCHMARK.md has no **Total** row under a Merges/Added header");
}
