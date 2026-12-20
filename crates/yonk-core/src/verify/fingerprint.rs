//! A content fingerprint of the sources that decide what a scan contains.
//!
//! `build.rs` includes this file by path, so it uses std only. It replaces a
//! hand-bumped cache version: two branches that each change a scanner get
//! different fingerprints, and so does their merge, with no way to forget.

use std::io;
use std::path::{Path, PathBuf};

/// Directories (relative to the crate root) whose `.rs` files are hashed.
const DIRS: [&str; 2] = ["src/verify", "src/parse"];

/// `<pkg>-<16 hex digits>`: an FNV-1a hash over the scanner, parser and
/// manifest sources under `root`. Test files (`tests.rs`) and `fixtures/`
/// directories are ignored, so editing them does not invalidate caches.
pub fn fingerprint(root: &Path, pkg: &str) -> io::Result<String> {
    let mut files: Vec<(String, PathBuf)> =
        vec![("Cargo.toml".to_string(), root.join("Cargo.toml"))];
    for dir in DIRS {
        collect(&root.join(dir), dir, &mut files)?;
    }
    files.sort();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for (rel, path) in &files {
        let bytes = std::fs::read(path)?;
        feed(&mut hash, rel.as_bytes());
        feed(&mut hash, &[0]);
        feed(&mut hash, &bytes);
        feed(&mut hash, &(bytes.len() as u64).to_le_bytes());
    }
    Ok(format!("{pkg}-{hash:016x}"))
}

fn feed(hash: &mut u64, bytes: &[u8]) {
    for b in bytes {
        *hash ^= u64::from(*b);
        *hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
}

fn collect(dir: &Path, rel: &str, out: &mut Vec<(String, PathBuf)>) -> io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        let rel = format!("{rel}/{name}");
        if entry.file_type()?.is_dir() {
            if name != "fixtures" {
                collect(&path, &rel, out)?;
            }
        } else if name.ends_with(".rs") && name != "tests.rs" {
            out.push((rel, path));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(tag: &str, files: &[(&str, &str)]) -> PathBuf {
        let root = std::env::temp_dir().join(format!("yonk-fp-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (rel, text) in files {
            let path = root.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        root
    }

    const BASE: [(&str, &str); 6] = [
        ("src/verify/a.rs", "fn a() {}\n"),
        ("src/verify/b.rs", "fn b() {}\n"),
        ("src/verify/tests.rs", "// t\n"),
        ("src/verify/fixtures/x.rs", "// x\n"),
        ("src/parse/p.rs", "fn p() {}\n"),
        ("Cargo.toml", "[package]\n"),
    ];

    fn with(edits: &[(&str, &str)]) -> Vec<(&'static str, &'static str)> {
        let mut files = BASE.to_vec();
        for (path, text) in edits {
            let slot = files.iter_mut().find(|f| f.0 == *path).unwrap();
            // Leak is fine in a test: the table is tiny.
            slot.1 = Box::leak(text.to_string().into_boxed_str());
        }
        files
    }

    fn fp(tag: &str, files: &[(&str, &str)]) -> String {
        let root = tree(tag, files);
        let value = fingerprint(&root, "1.0.0").unwrap();
        let _ = std::fs::remove_dir_all(&root);
        value
    }

    #[test]
    fn fingerprint_tracks_scanner_sources_only() {
        let base = fp("base", &BASE);
        assert_eq!(base, fp("again", &BASE), "deterministic");
        assert!(base.starts_with("1.0.0-") && base.len() == "1.0.0-".len() + 16);

        // Parallel edits to different files, and their merge, all differ.
        let a = fp("a", &with(&[("src/verify/a.rs", "fn a() { 1; }\n")]));
        let b = fp("b", &with(&[("src/verify/b.rs", "fn b() { 2; }\n")]));
        let both = fp(
            "ab",
            &with(&[
                ("src/verify/a.rs", "fn a() { 1; }\n"),
                ("src/verify/b.rs", "fn b() { 2; }\n"),
            ]),
        );
        let all = [&base, &a, &b, &both];
        for (i, x) in all.iter().enumerate() {
            for y in &all[i + 1..] {
                assert_ne!(x, y);
            }
        }

        // Tests and fixtures are ignored.
        assert_eq!(
            base,
            fp("t", &with(&[("src/verify/tests.rs", "// changed\n")]))
        );
        assert_eq!(
            base,
            fp("f", &with(&[("src/verify/fixtures/x.rs", "// y\n")]))
        );

        // Parser and manifest edits count.
        assert_ne!(
            base,
            fp("p", &with(&[("src/parse/p.rs", "fn p() { 3; }\n")]))
        );
        assert_ne!(base, fp("c", &with(&[("Cargo.toml", "[package]\n# g\n")])));

        // Moving bytes between adjacent files changes the value.
        let moved = fp(
            "mv",
            &with(&[
                ("src/verify/a.rs", "fn a() "),
                ("src/verify/b.rs", "{}\nfn b() {}\n"),
            ]),
        );
        assert_ne!(base, moved);
    }

    #[test]
    fn missing_dirs_are_an_error() {
        let root = tree("empty", &[("Cargo.toml", "")]);
        assert!(fingerprint(&root, "1.0.0").is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
