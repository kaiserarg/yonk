//! Claude plugin listing icon
//! (`integrations/claude-plugin/.claude-plugin/icon.png`).
//!
//! - `plugin_icon_fits_the_directory`: a PNG, square, 512 to 2048 px, under
//!   1 MB (the directory allows 2 MB), with its SVG source next to it.
//!
//! No network access.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::PathBuf;

fn plugin_dir() -> PathBuf {
    test_support::manifest_dir().join("../../integrations/claude-plugin/.claude-plugin")
}

/// Width and height from a PNG's IHDR chunk.
fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    const SIG: &[u8] = b"\x89PNG\r\n\x1a\n";
    if bytes.len() < 24 || &bytes[..8] != SIG || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let be = |b: &[u8]| u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
    Some((be(&bytes[16..20]), be(&bytes[20..24])))
}

#[test]
fn plugin_icon_fits_the_directory() {
    let dir = plugin_dir();
    let bytes = std::fs::read(dir.join("icon.png")).expect("icon.png is missing");
    let (w, h) = png_size(&bytes).expect("icon.png is not a PNG");
    assert_eq!(w, h, "icon must be square, got {w}x{h}");
    assert!(
        (512..=2048).contains(&w),
        "icon must be 512 to 2048 px, got {w}"
    );
    assert!(
        bytes.len() < 1024 * 1024,
        "icon.png is {} bytes",
        bytes.len()
    );

    let svg = std::fs::read_to_string(dir.join("icon.svg")).expect("icon.svg source is missing");
    assert!(
        svg.contains(&format!("viewBox=\"0 0 {w} {h}\"")),
        "icon.svg viewBox must match icon.png"
    );
    for bad in [
        "@import",
        "@font-face",
        "href=\"http",
        "url(http",
        "<image",
        "<text",
    ] {
        assert!(!svg.contains(bad), "icon.svg must not use `{bad}`");
    }
}

#[test]
fn png_size_rejects_non_png() {
    assert_eq!(png_size(b"GIF89a"), None);
    assert_eq!(png_size(&[0u8; 32]), None);
}
