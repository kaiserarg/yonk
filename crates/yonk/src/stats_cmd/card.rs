//! `yonk stats --card`: a shareable 1200x630 SVG (the Open Graph image size)
//! of what yonk saved over a period. Plain SVG text, no image libraries and no
//! network: the card is written locally and only leaves the machine if the
//! user posts it.

use std::fmt::Write as _;

use crate::goose;
use yonk_core::stats::{self, Period, Totals};

const W: u32 = 1200;
const H: u32 = 630;
const BG: &str = "#0f1112";
const TEXT: &str = "#ffffff";
const MUTED: &str = "#a5abb0";
const LINE: &str = "#3a3f43";
const TRACK: &str = "#2b2f32";
const ACCENT: &str = "#ff7a3d";
const FONT: &str = "'Instrument Sans', -apple-system, BlinkMacSystemFont, 'Segoe UI', Helvetica, Arial, sans-serif";

/// Squares in a language's bar.
const SQUARES: u64 = 18;

/// Render the card. Deterministic: the same totals and period give the same
/// bytes, so the output can be snapshot-tested.
pub fn render(t: &Totals, period: Period) -> String {
    let mut s = String::with_capacity(8192);
    let avoided = t.conflicts_avoided;
    let headline = format!(
        "merge conflict{} avoided {}",
        if avoided == 1 { "" } else { "s" },
        period.label()
    );
    let n = group(avoided);
    let art = pixel_number(&n);
    let columns = art[0].len() as u32;
    let _ = write!(
        s,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{W}" height="{H}" viewBox="0 0 {W} {H}" role="img" aria-labelledby="title">
<title id="title">yonk: {n} {headline}</title>
<rect width="{W}" height="{H}" fill="{BG}"/>
<g transform="translate(60 52) scale(3)" shape-rendering="crispEdges">{goose}</g>
<path transform="translate(60 {ny}) scale({px})" shape-rendering="crispEdges" fill="{TEXT}" d="{digits}"/>
<g font-family="{FONT}">
<text x="122" y="88" font-size="36" font-weight="600" letter-spacing="-1.6" fill="{TEXT}">yonk</text>
<text x="1140" y="84" font-size="20" fill="{MUTED}" text-anchor="end">github.com/kaiserarg/yonk</text>
<text x="60" y="424" font-size="36" font-weight="500" letter-spacing="-0.9" fill="{TEXT}">{headline}</text>
"#,
        goose = goose::svg(TEXT, ACCENT),
        // As large as fits beside the languages, standing on one line.
        px = pixel_size(columns),
        ny = 360 - 7 * pixel_size(columns),
        digits = goose::pixels(&art, b'#'),
    );

    // Three numbers under the headline.
    let tiles = [
        (t.merges, "merges", TEXT),
        (t.merges_saved, "Git would have stopped", TEXT),
        (t.breaks_caught, "semantic breaks caught", ACCENT),
    ];
    for (i, (value, label, color)) in tiles.iter().enumerate() {
        let v = group(*value);
        let _ = write!(
            s,
            r#"<rect x="{x}" y="484" width="339" height="1" fill="{LINE}"/>
<text x="{x}" y="538" font-size="{fs}" font-weight="500" letter-spacing="-1" fill="{color}">{v}</text>
<text x="{x}" y="570" font-size="20" fill="{MUTED}">{label}</text>
"#,
            x = 60 + i as u32 * 371,
            fs = fit(&v, 44, 330),
        );
    }

    // Top languages, as rows of squares scaled to the busiest one.
    let top = stats::top_languages(t, 4);
    if top.is_empty() {
        let _ = writeln!(
            s,
            r#"<text x="784" y="360" font-size="22" fill="{MUTED}">no merges yet</text>"#,
        );
    }
    let max = top.iter().map(|(_, b)| b.merges).max().unwrap_or(1).max(1);
    for (i, (name, b)) in top.iter().enumerate() {
        // The last one ends level with the headline.
        let y = 408 - (top.len() - i) as u32 * 68 + 68;
        let full = (b.merges as f64 / max as f64 * SQUARES as f64).round() as u64;
        let full = full.clamp(1, SQUARES);
        let _ = write!(
            s,
            r#"<text x="784" y="{ty}" font-size="22" font-weight="600" fill="{TEXT}">{name}</text>
<text x="1140" y="{ty}" font-size="20" fill="{MUTED}" text-anchor="end">{m} merge{ms}</text>
<path shape-rendering="crispEdges" fill="{TEXT}" d="{on}"/>
"#,
            ty = y - 12,
            name = escape(&display_name(name)),
            m = group(b.merges),
            ms = if b.merges == 1 { "" } else { "s" },
            on = squares(0..full, y),
        );
        if full < SQUARES {
            let _ = writeln!(
                s,
                r#"<path shape-rendering="crispEdges" fill="{TRACK}" d="{}"/>"#,
                squares(full..SQUARES, y)
            );
        }
    }
    s.push_str("</g>\n</svg>\n");
    s
}

/// The path of the squares `range` of the bar whose top is at `y`.
fn squares(range: std::ops::Range<u64>, y: u32) -> String {
    range
        .map(|i| format!("M{} {y}h16v16h-16z", 784 + i * 20))
        .collect()
}

/// The size of a pixel, so that a number this many pixels wide ends before
/// the languages.
fn pixel_size(columns: u32) -> u32 {
    (660 / columns.max(1)).clamp(1, 28)
}

/// A number from [`group`] in the pixels of the logo: 7 rows, `#` is ink.
fn pixel_number(text: &str) -> [String; 7] {
    let mut rows: [String; 7] = Default::default();
    for c in text.chars() {
        let glyph: [&str; 7] = match c {
            '0' => [
                ".###.", "#...#", "#...#", "#...#", "#...#", "#...#", ".###.",
            ],
            '1' => [
                "..#..", ".##..", "..#..", "..#..", "..#..", "..#..", ".###.",
            ],
            '2' => [
                "####.", "....#", "....#", ".###.", "#....", "#....", "#####",
            ],
            '3' => [
                "####.", "....#", "....#", ".###.", "....#", "....#", "####.",
            ],
            '4' => [
                "#..#.", "#..#.", "#..#.", "#####", "...#.", "...#.", "...#.",
            ],
            '5' => [
                "#####", "#....", "#....", "####.", "....#", "....#", "####.",
            ],
            '6' => [
                ".###.", "#....", "#....", "####.", "#...#", "#...#", ".###.",
            ],
            '7' => [
                "#####", "....#", "...#.", "...#.", "..#..", "..#..", "..#..",
            ],
            '8' => [
                ".###.", "#...#", "#...#", ".###.", "#...#", "#...#", ".###.",
            ],
            '9' => [
                ".###.", "#...#", "#...#", ".####", "....#", "....#", ".###.",
            ],
            _ => [".", ".", ".", ".", ".", "#", "#"],
        };
        for (row, part) in rows.iter_mut().zip(glyph) {
            if !row.is_empty() {
                row.push('.');
            }
            row.push_str(part);
        }
    }
    rows
}

/// A font size, at most `max`, at which `text` fits in `width` px (digits are
/// about 0.6 em wide), so huge counts shrink instead of overflowing.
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
        assert!(svg.contains("avoided all time<"));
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
    }

    /// Saved tokens are an estimate nobody has measured on real agents, so a
    /// card that people post doesn't claim them.
    #[test]
    fn card_claims_no_tokens() {
        assert!(!render(&fixed(), Period::Week).contains("token"));
    }

    #[test]
    fn the_number_is_drawn_in_pixels_and_always_fits() {
        for (n, size) in [
            (7, 28),
            (347, 28),
            (12_345, 21),
            (1_234_567, 14),
            (u64::MAX, 5),
        ] {
            let text = group(n);
            let art = pixel_number(&text);
            let columns = art[0].len();
            assert!(art.iter().all(|row| row.len() == columns), "{text}");
            assert_eq!(pixel_size(columns as u32), size, "{text}: {columns}");
            assert!(columns as u32 * size <= 660, "{text}");
        }
        // No two digits look the same.
        let digits: std::collections::BTreeSet<_> =
            (0..10).map(|n| pixel_number(&group(n))).collect();
        assert_eq!(digits.len(), 10);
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
        assert_eq!(display_name("go"), "Go");
        assert_eq!(fit("347", 168, 640), 168);
        assert!(fit("18,446,744,073,709,551,615", 168, 640) < 168);
        assert_eq!(display_name("averyveryverylongname"), "averyveryver…");
        assert_eq!(escape("a\u{7}b"), "ab");
    }
}
