//! Generates the module list of `tests/suite.rs`, the one test program that
//! holds this crate's integration tests.
//!
//! Cargo builds every file in `tests/` as a program of its own by default. With
//! hundreds of files, linking them and running them one after another was most
//! of a CI run, so `Cargo.toml` turns that off (`autotests = false`) and
//! `tests/suite.rs` includes each file as a module. A new `tests/foo.rs` joins
//! the suite in the next clean build, or after `touch tests/suite.rs` (which
//! `every_test_file_is_in_the_suite` asks for): run it with
//! `cargo test --test suite foo::`. A file that needs a program of its own gets a `[[test]]` entry in `Cargo.toml`.

use std::fmt::Write as _;
use std::path::Path;

/// Writes `$OUT_DIR/suite.rs`: one `mod` per `tests/*.rs` that isn't a target of its own,
/// and their names as `FILES`.
pub fn write(root: &Path, out_dir: &Path) -> std::io::Result<()> {
    let manifest = std::fs::read_to_string(root.join("Cargo.toml"))?;
    let mut names = Vec::new();
    // A published crate may leave its tests out: then the suite is empty.
    if let Ok(dir) = std::fs::read_dir(root.join("tests")) {
        for entry in dir {
            let name = entry?.file_name().to_string_lossy().into_owned();
            if let Some(stem) = name.strip_suffix(".rs") {
                if !manifest.contains(&format!("path = \"tests/{name}\"")) {
                    names.push(stem.to_string());
                }
            }
        }
    }
    names.sort();
    let mut text = format!("const FILES: &[&str] = &{names:?};\n");
    for name in names {
        let path = root.join("tests").join(format!("{name}.rs"));
        let _ = writeln!(text, "#[path = {path:?}]\nmod {name};");
    }
    let out = out_dir.join("suite.rs");
    // Unchanged text keeps its timestamp, so nothing is rebuilt for it.
    if std::fs::read_to_string(&out).ok().as_deref() != Some(text.as_str()) {
        std::fs::write(&out, text)?;
    }
    Ok(())
}
