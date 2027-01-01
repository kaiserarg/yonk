//! Yonk's logo, a 16 by 16 pixel goose, for a terminal and for an SVG.

/// `#` is the bird, `o` its bill and feet. The same goose as `site/art/mark.txt`.
const MARK: [&str; 16] = [
    "          ###",
    "         #####",
    "         ## #oo",
    "         #####oo",
    "         ###",
    "         ###",
    "         ###",
    "#        ###",
    "##     #####",
    "############",
    "#############",
    "####     ####",
    " ####   ####",
    "  #########",
    "     o  o",
    "     oo oo",
];

/// The goose in a colored terminal: 8 lines, each 16 columns wide, two pixels
/// to a character. The bird has the terminal's text color, so it shows on a
/// dark and on a light background.
pub fn terminal() -> Vec<String> {
    MARK.chunks(2)
        .map(|rows| {
            let pixel = |row: usize, x: usize| rows[row].as_bytes().get(x).copied();
            (0..16)
                .map(|x| match (pixel(0, x), pixel(1, x)) {
                    (Some(b'#'), Some(b'#')) => "█",
                    (Some(b'o'), Some(b'o')) => "\x1b[38;5;209m█\x1b[0m",
                    // Swapped, since the text color can't be a background.
                    (Some(b'o'), Some(b'#')) => "\x1b[48;5;209;7m▀\x1b[0m",
                    (Some(b'#'), Some(b'o')) => "\x1b[48;5;209;7m▄\x1b[0m",
                    (Some(b'#'), _) => "▀",
                    (_, Some(b'#')) => "▄",
                    (Some(b'o'), _) => "\x1b[38;5;209m▀\x1b[0m",
                    (_, Some(b'o')) => "\x1b[38;5;209m▄\x1b[0m",
                    _ => " ",
                })
                .collect()
        })
        .collect()
}

/// SVG paths of the goose, one unit to a pixel.
pub fn svg(bird: &str, bill: &str) -> String {
    format!(
        r#"<path fill="{bird}" d="{}"/><path fill="{bill}" d="{}"/>"#,
        pixels(&MARK, b'#'),
        pixels(&MARK, b'o')
    )
}

/// The path of every `ink` pixel in `art`, one rectangle to a run.
pub fn pixels<S: AsRef<str>>(art: &[S], ink: u8) -> String {
    let mut d = String::new();
    for (y, row) in art.iter().enumerate() {
        let row = row.as_ref().as_bytes();
        let mut x = 0;
        while x < row.len() {
            let run = row[x..].iter().take_while(|b| **b == ink).count();
            if run > 0 {
                d += &format!("M{x} {y}h{run}v1h-{run}z");
            }
            x += run.max(1);
        }
    }
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_goose_is_the_sites_logo() {
        let site = crate::test_support::manifest_dir().join("../../site");
        let text = std::fs::read_to_string(site.join("art/mark.txt")).unwrap();
        assert_eq!(text.lines().collect::<Vec<_>>(), MARK);
        // And drawn the same way as its favicon.
        let favicon = std::fs::read_to_string(site.join("src/favicon.svg")).unwrap();
        for ink in *b"#o" {
            assert!(favicon.contains(&pixels(&MARK, ink)));
        }
    }

    #[test]
    fn in_a_terminal_it_is_8_lines_of_16_columns() {
        let lines = terminal();
        assert_eq!(lines.len(), 8);
        for line in &lines {
            let mut columns = 0;
            for part in line.split('\x1b') {
                let text = part.split_once('m').map_or(part, |(_, text)| text);
                columns += text.chars().count();
            }
            assert_eq!(columns, 16, "{line:?}");
        }
        // The bill's upper row has the bird's head under its first pixel.
        assert!(lines[1].contains("\x1b[48;5;209;7m▀\x1b[0m"));
    }
}
