//! `yonk stats --card`: a shareable 1200x630 SVG (the Open Graph image size)
//! of what yonk saved over a period. Plain SVG text, no image libraries and no
//! network: the card is written locally and only leaves the machine if the
//! user posts it.

use std::fmt::Write as _;

use yonk_core::stats::{self, Period, Totals};

const W: u32 = 1200;
const H: u32 = 630;
const BG: &str = "#0f172a";
const PANEL: &str = "#1e293b";
const TEXT: &str = "#f8fafc";
const MUTED: &str = "#94a3b8";
const ACCENT: &str = "#4ade80";
const BAR: &str = "#38bdf8";
const FONT: &str = "-apple-system, BlinkMacSystemFont, 'Segoe UI', Helvetica, Arial, sans-serif";

/// Render the card. Deterministic: the same totals and period give the same
/// bytes, so the output can be snapshot-tested.
pub fn render(t: &Totals, period: Period) -> String {
    let mut s = String::with_capacity(4096);
    let avoided = t.conflicts_avoided;
    let headline = format!(
        "merge conflict{} avoided {}",
        if avoided == 1 { "" } else { "s" },
        period.label()
    );
    let _ = write!(
        s,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{W}" height="{H}" viewBox="0 0 {W} {H}" role="img" aria-labelledby="title">
<title id="title">yonk: {n} {headline}</title>
<rect width="{W}" height="{H}" rx="24" fill="{BG}"/>
<g font-family="{FONT}">
<text x="64" y="104" font-size="44" font-weight="700" fill="{TEXT}">yonk</text>
<text x="190" y="104" font-size="24" fill="{MUTED}">semantic merges for parallel agents</text>
<rect x="{px}" y="66" width="200" height="48" rx="24" fill="{PANEL}"/>
<text x="{pcx}" y="99" font-size="22" font-weight="600" fill="{ACCENT}" text-anchor="middle">{period_up}</text>
<text x="64" y="300" font-size="{hero_fs}" font-weight="800" fill="{ACCENT}">{n}</text>
<text x="64" y="356" font-size="32" fill="{TEXT}">{headline}</text>
"#,
        n = group(avoided),
        hero_fs = fit(&group(avoided), 168, 640),
        px = W - 64 - 200,
        pcx = W - 64 - 100,
        period_up = period.label().to_ascii_uppercase(),
    );

    // Tokens saved by agent views, under the headline, once any were recorded.
    if t.views > 0 {
        let tokens = t.tokens_saved();
        let _ = writeln!(
            s,
            r#"<text x="64" y="392" font-size="22" fill="{MUTED}"><tspan font-weight="700" fill="{BAR}">~{n} token{ts}</tspan> saved by agent views (vs git output)</text>"#,
            n = group(tokens),
            ts = if tokens == 1 { "" } else { "s" },
        );
    }

    // Three tiles under the headline.
    let tiles = [
        (t.merges, "merges"),
        (t.merges_saved, "merges git would have conflicted"),
        (t.breaks_caught, "semantic breaks caught"),
    ];
    for (i, (value, label)) in tiles.iter().enumerate() {
        let x = 64 + i as u32 * 216;
        let _ = write!(
            s,
            r#"<rect x="{x}" y="408" width="200" height="132" rx="16" fill="{PANEL}"/>
<text x="{tx}" y="470" font-size="{fs}" font-weight="700" fill="{TEXT}">{v}</text>
"#,
            tx = x + 24,
            v = group(*value),
            fs = fit(&group(*value), 48, 160),
        );
        // Wrap the label onto at most two short lines.
        for (j, line) in wrap(label, 20).iter().enumerate() {
            let _ = writeln!(
                s,
                r#"<text x="{tx}" y="{ty}" font-size="18" fill="{MUTED}">{l}</text>"#,
                tx = x + 24,
                ty = 500 + j as u32 * 22,
                l = escape(line),
            );
        }
    }

    // Top languages, as bars scaled to the busiest one.
    let lx = 760;
    let _ = write!(
        s,
        r#"<rect x="{lx}" y="168" width="376" height="372" rx="16" fill="{PANEL}"/>
<text x="{tx}" y="216" font-size="22" font-weight="600" fill="{MUTED}">TOP LANGUAGES</text>
"#,
        tx = lx + 28,
    );
    let top = stats::top_languages(t, 4);
    if top.is_empty() {
        let _ = writeln!(
            s,
            r#"<text x="{tx}" y="268" font-size="22" fill="{MUTED}">no merges yet</text>"#,
            tx = lx + 28,
        );
    }
    let max = top.iter().map(|(_, b)| b.merges).max().unwrap_or(1).max(1);
    for (i, (name, b)) in top.iter().enumerate() {
        let y = 262 + i as u32 * 72;
        let bar = ((b.merges as f64 / max as f64) * 320.0).round().max(4.0) as u32;
        let _ = write!(
            s,
            r#"<text x="{tx}" y="{y}" font-size="24" font-weight="600" fill="{TEXT}">{name}</text>
<text x="{rx}" y="{y}" font-size="20" fill="{MUTED}" text-anchor="end">{m} merge{ms}</text>
<rect x="{tx}" y="{by}" width="320" height="10" rx="5" fill="{BG}"/>
<rect x="{tx}" y="{by}" width="{bar}" height="10" rx="5" fill="{BAR}"/>
"#,
            tx = lx + 28,
            rx = lx + 348,
            by = y + 14,
            name = escape(&display_name(name)),
            m = group(b.merges),
            ms = if b.merges == 1 { "" } else { "s" },
        );
    }

    let _ = write!(
        s,
        r#"<text x="64" y="594" font-size="20" fill="{MUTED}">Counted locally by yonk. github.com/kaiserarg/yonk</text>
</g>
</svg>
"#
    );
    s
}

/// A font size, at most `max`, at which `text` fits in `width` px (bold
/// digits are about 0.6 em wide), so huge counts shrink instead of
/// overflowing their box.
fn fit(text: &str, max: u32, width: u32) -> u32 {
    let chars = text.chars().count().max(1) as u32;
    (width * 10 / (chars * 6)).clamp(12, max)
}

/// `1234567` -> `1,234,567`.
fn group(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// A friendly name for a stats language key; unknown keys are shown as-is,
/// cut to fit the panel.
fn display_name(key: &str) -> String {
    let known = match key {
        "typescript" => "TypeScript",
        "tsx" => "TSX",
        "javascript" => "JavaScript",
        "python" => "Python",
        "go" => "Go",
        "rust" => "Rust",
        "java" => "Java",
        "csharp" => "C#",
        "ruby" => "Ruby",
        _ => "",
    };
    if !known.is_empty() {
        return known.to_owned();
    }
    let mut name: String = key.chars().take(12).collect();
    if key.chars().count() > 12 {
        name.push('…');
    }
    name
}

/// Greedy word wrap into lines of at most `width` chars (a long word gets
/// its own line).
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        match lines.last_mut() {
            Some(l) if l.chars().count() + 1 + word.chars().count() <= width => {
                l.push(' ');
                l.push_str(word);
            }
            _ => lines.push(word.to_owned()),
        }
    }
    lines
}

/// Escape text for an SVG text node or attribute.
fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use yonk_core::stats::Bucket;

    fn snapshot() -> std::path::PathBuf {
        crate::test_support::manifest_dir().join("tests/snapshots/stats_card_week.svg")
    }

    fn fixed() -> Totals {
        let mut t = Totals {
            merges: 1284,
            clean: 1270,
            conflicted: 14,
            merges_saved: 213,
            conflicts_avoided: 347,
            conflicts_left: 19,
            breaks_caught: 5,
            views: 412,
            view_bytes: 183_000,
            view_git_bytes: 2_431_000,
            ..Totals::default()
        };
        for (k, merges, avoided) in [
            ("typescript", 802, 240),
            ("python", 311, 71),
            ("go", 140, 36),
            ("other", 31, 0),
        ] {
            t.by_language.insert(
                k.to_owned(),
                Bucket {
                    merges,
                    conflicts_avoided: avoided,
                },
            );
        }
        t
    }

    /// Snapshot of the card for fixed stats. Regenerate with
    /// `YONK_UPDATE_SNAPSHOTS=1 cargo test -p yonk stats_card`.
    #[test]
    fn stats_card_snapshot() {
        let got = render(&fixed(), Period::Week);
        if std::env::var_os("YONK_UPDATE_SNAPSHOTS").is_some() {
            std::fs::write(snapshot(), &got).unwrap();
        }
        let want = std::fs::read_to_string(snapshot()).expect("snapshot exists");
        assert_eq!(got, want, "card changed; see the test doc to regenerate");
    }

    #[test]
    fn card_is_well_formed_and_escapes_language_names() {
        let mut t = fixed();
        t.by_language.insert(
            "<script>&\"'".to_owned(),
            Bucket {
                merges: 5000,
                conflicts_avoided: 1,
            },
        );
        let svg = render(&t, Period::All);
        assert!(svg.starts_with("<svg ") && svg.ends_with("</svg>\n"));
        assert!(!svg.contains("<script>"), "{svg}");
        assert!(svg.contains("&lt;script&gt;&amp;&quot;&apos;"), "{svg}");
        assert!(svg.contains("ALL TIME"));
        // Balanced tags: every opening element is closed or self-closing.
        let starts = svg.matches('<').count() - svg.matches("</").count();
        let ends = svg.matches("</").count() + svg.matches("/>").count();
        assert_eq!(starts, ends, "{svg}");
    }

    #[test]
    fn empty_stats_render_a_placeholder() {
        let svg = render(&Totals::default(), Period::Month);
        assert!(svg.contains("no merges yet"));
        assert!(svg.contains("merge conflicts avoided this month"));
        assert!(svg.contains(">0</text>"));
        // No agent views recorded: no tokens line.
        assert!(!svg.contains("token"), "{svg}");
    }

    #[test]
    fn card_shows_tokens_saved_by_views() {
        let svg = render(&fixed(), Period::Week);
        // (2,431,000 - 183,000) / 4 bytes per token.
        assert!(
            svg.contains(">~562,000 tokens</tspan> saved by agent views"),
            "{svg}"
        );
    }

    #[test]
    fn helpers() {
        for (n, want) in [
            (0, "0"),
            (999, "999"),
            (1000, "1,000"),
            (1234567, "1,234,567"),
        ] {
            assert_eq!(group(n), want);
        }
        assert_eq!(
            wrap("merges git would have conflicted", 20),
            ["merges git would", "have conflicted"]
        );
        assert_eq!(display_name("go"), "Go");
        assert_eq!(fit("347", 168, 640), 168);
        assert!(fit("18,446,744,073,709,551,615", 168, 640) < 168);
        assert_eq!(display_name("averyveryverylongname"), "averyveryver…");
        assert_eq!(escape("a\u{7}b"), "ab");
    }
}
