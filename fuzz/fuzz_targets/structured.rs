//! Fuzz structured mergers directly and through merge_files. Run with -max_len=4096.
//!
//! The low seven bits of byte zero select a path modulo twenty. With the high
//! bit clear, split the remainder on NUL into base, ours and theirs (lossy
//! UTF-8, missing parts empty). With it set, four fields supply a shared
//! key and three values for a divergent edit.

#![no_main]

use libfuzzer_sys::fuzz_target;
use std::path::Path;
use yonk_core::{
    merge_files,
    structured::{self, Structured},
    MergeOptions, MergeOutcome,
};

// Preserve indices for saved seeds.
const PATHS: [&str; 20] = [
    "f.json",
    "f.yaml",
    "f.toml",
    "go.mod",
    "package.json",
    ".pre-commit-config.yaml",
    "package-lock.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "Cargo.lock",
    "uv.lock",
    "poetry.lock",
    "go.sum",
    "CHANGELOG.md",
    "README.md",
    ".github/workflows/ci.yml",
    "compose.yaml",
    "tsconfig.json",
    "requirements.txt",
    "pom.xml",
];

fn run(idx: usize, base: &str, ours: &str, theirs: &str) -> Structured {
    if PATHS[idx] == "f.yaml" {
        // Plain YAML takes the line fallback in merge_files.
        return structured::yaml::merge(base, ours, theirs);
    }
    // All remaining paths are constants with registered formats.
    let format = structured::format_for(Path::new(PATHS[idx])).unwrap();
    structured::merge(format, base, ours, theirs)
}

fn divergent(idx: usize, data: &[u8]) {
    if data.len() < 4 {
        return;
    }
    let data = &data[..data.len().min(32)];
    let field = |i: usize, start: u8, radix: u8| -> String {
        data[i * data.len() / 4..(i + 1) * data.len() / 4]
            .iter()
            .map(|b| char::from(start + b % radix))
            .collect()
    };
    // Avoid special keys with bump or union rules.
    let key = format!("x{}", field(0, b'a', 26));
    let path = PATHS[idx];
    let document = |i| {
        let v = if path == "go.mod" {
            field(i, b'0', 10)
        } else {
            field(i, b'a', 26)
        };
        match path {
            "f.json" | "package.json" => format!("{{\n  \"{key}\": \"{v}\"\n}}\n"),
            "f.yaml" => format!("{key}: {v}\n"),
            "f.toml" => format!("{key} = \"{v}\"\n"),
            "go.mod" => format!("module example.com/m\n\ngo 1.21\n\nrequire example.com/{key} v1.{v}.0\n"),
            ".pre-commit-config.yaml" => format!("ci:\n  {key}: {v}\nrepos:\n- repo: https://example.com/r\n  rev: v1.0.0\n  hooks:\n  - id: h\n"),
            "package-lock.json" => format!("{{\n  \"name\": \"m\",\n  \"lockfileVersion\": 3,\n  \"packages\": {{\n    \"node_modules/{key}\": {{\n      \"resolved\": \"https://e.com/{v}.tgz\"\n    }}\n  }}\n}}\n"),
            "pnpm-lock.yaml" => format!("lockfileVersion: '9.0'\n\nsettings:\n  {key}: {v}\n"),
            "yarn.lock" => format!("# yarn lockfile v1\n\n\n{key}@^1.0.0:\n  version \"1.0.0\"\n  resolved \"https://e.com/{v}.tgz\"\n"),
            "Cargo.lock" => format!("version = 4\n\n[[package]]\nname = \"{key}\"\nversion = \"1.0.0\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\nchecksum = \"{v}\"\n"),
            "uv.lock" => format!("version = 1\n\n[[package]]\nname = \"{key}\"\nversion = \"1.0.0\"\nsource = {{ registry = \"https://pypi.org/simple\" }}\nsdist = {{ url = \"https://e.com/{v}.tar.gz\" }}\n"),
            "poetry.lock" => format!("[[package]]\nname = \"{key}\"\nversion = \"1.0.0\"\ndescription = \"{v}\"\noptional = false\npython-versions = \"*\"\n\n[metadata]\nlock-version = \"2.0\"\npython-versions = \"*\"\ncontent-hash = \"h\"\n"),
            "go.sum" => format!("example.com/{key} v1.0.0 h1:{v}=\n"),
            "CHANGELOG.md" => format!("# Changelog\n\n## [Unreleased]\n\n- {key}: {v}\n"),
            "README.md" => format!("# T\n\n## {key}\n\n{v}\n"),
            ".github/workflows/ci.yml" => format!("on: push\njobs:\n  {key}:\n    runs-on: ubuntu-latest\n    steps:\n      - uses: example/{key}@{v}\n"),
            "compose.yaml" => format!("services:\n  {key}:\n    image: {v}\n"),
            "tsconfig.json" => format!("{{\n  // c\n  \"compilerOptions\": {{\n    \"{key}\": \"{v}\"\n  }}\n}}\n"),
            "requirements.txt" => format!("{key} @ https://e.com/{v}.tar.gz\n"),
            "pom.xml" => format!("<project>\n  <dependencies>\n    <dependency>\n      <groupId>g</groupId>\n      <artifactId>{key}</artifactId>\n      <version>{v}</version>\n    </dependency>\n  </dependencies>\n</project>\n"),
            _ => unreachable!(),
        }
    };
    let (base, ours, theirs) = (document(1), document(2), document(3));
    if base == ours || base == theirs || ours == theirs {
        return;
    }
    if let Structured::Clean(result) = run(idx, &base, &ours, &theirs) {
        panic!("{path}: divergent edits merged cleanly: {result:?}");
    }
    let outcome = merge_files(
        Path::new(path),
        &base,
        &ours,
        &theirs,
        &MergeOptions::default(),
    )
    .expect("Ok for every input");
    assert!(
        matches!(outcome, MergeOutcome::Conflict { .. }),
        "{path}: {outcome:?}"
    );
}

fuzz_target!(|data: &[u8]| {
    let Some((&sel, rest)) = data.split_first() else {
        return;
    };
    let idx = usize::from(sel & 0x7f) % PATHS.len();
    if sel & 0x80 != 0 {
        return divergent(idx, rest);
    }
    let path = PATHS[idx];
    let mut parts = rest.splitn(3, |&b| b == 0);
    let mut next = || String::from_utf8_lossy(parts.next().unwrap_or_default());
    let (base, ours, theirs) = (next(), next(), next());
    merge_files(
        Path::new(path),
        &base,
        &ours,
        &theirs,
        &MergeOptions::default(),
    )
    .expect("Ok for every input");
    if let Structured::Clean(result) = run(idx, &base, &ours, &theirs) {
        // Markdown and changelog return Unsupported when the line merge
        // is clean, which always holds for three identical inputs.
        if !matches!(path, "CHANGELOG.md" | "README.md") {
            assert!(
                !matches!(run(idx, &result, &result, &result), Structured::Unsupported),
                "{path}: unsupported clean output: {result:?}"
            );
        }
        if ours == theirs || theirs == base {
            assert_eq!(result, ours, "{path}");
        } else if ours == base {
            assert_eq!(result, theirs, "{path}");
        }
    }
});
