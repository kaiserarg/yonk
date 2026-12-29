//! `-p` plugins in pytest config and autoloaded `pytest11` entry points.
//!
//! pytest loads every `-p X` of `addopts` before collection, like a
//! `pytest_plugins` entry in the root `conftest.py`. This reads the specs
//! and packaging declarations textually. Missing a plugin can select fewer
//! tests, while matching an extra declaration can widen selection.
//!
//! The same files name the directories Python imports from: pytest's
//! [`pythonpath`] and the [`package_roots`] of the packaging tools.

use super::graph::MAX_PLUGINS;

/// The config file names read per directory.
pub(super) const CONFIG_FILES: [&str; 5] = [
    "pytest.ini",
    ".pytest.ini",
    "tox.ini",
    "setup.cfg",
    "pyproject.toml",
];

/// The plugin specs `-p X` / `-pX` in the `addopts` of the config file
/// `file_name` (its last path component) with contents `text`, in order.
pub(super) fn addopts_plugins(file_name: &str, text: &str) -> Vec<String> {
    let ini = |section| split_args(&ini_value(text, section, "addopts").join("\n"));
    specs(&match file_name {
        "pytest.ini" | ".pytest.ini" | "tox.ini" => ini("[pytest]"),
        "setup.cfg" => ini("[tool:pytest]"),
        "pyproject.toml" => toml_pytest_option(text, "addopts"),
        _ => Vec::new(),
    })
}

fn is_comment(line: &str) -> bool {
    line.starts_with('#') || line.starts_with(';')
}

/// Read static packaging declarations without executing setup.py.
pub(super) fn entry_point_plugins(file_name: &str, text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut add = |value: &str| {
        let module = value.split([':', '[']).next().unwrap_or_default().trim();
        if out.len() < MAX_PLUGINS && is_dotted(module) {
            out.push(module.to_owned());
        }
    };
    match file_name {
        "pyproject.toml" => {
            for (path, value) in toml_items(text) {
                let path: Vec<&str> = path.iter().map(String::as_str).collect();
                let rest = match path.as_slice() {
                    ["project", "entry-points", rest @ ..]
                    | ["tool", "poetry", "plugins", rest @ ..]
                    | ["tool", "flit", "entrypoints", rest @ ..] => rest,
                    _ => continue,
                };
                let inline_table = match rest {
                    ["pytest11"] if value.starts_with('{') => true,
                    ["pytest11", _] => false,
                    _ => continue,
                };
                for lit in literals(&value.chars().collect::<Vec<_>>(), inline_table) {
                    add(&lit);
                }
            }
        }
        "setup.cfg" => {
            for line in ini_value(text, "[options.entry_points]", "pytest11") {
                if let Some((_, value)) = line.split_once('=') {
                    add(value);
                }
            }
        }
        "setup.py" => {
            // Skip the key's closing quote. Later groups can only widen selection.
            if let Some((_, rest)) = text.split_once("pytest11") {
                let rest = rest.strip_prefix(['"', '\'']).unwrap_or(rest);
                for lit in literals(&rest.chars().collect::<Vec<_>>(), true) {
                    if let Some((_, value)) = lit.split_once('=') {
                        add(value);
                    }
                }
            }
        }
        _ => {}
    }
    out
}

/// The directories pytest's `pythonpath` option in the config file
/// `file_name` puts on `sys.path`, relative to the file's directory.
pub(super) fn pythonpath(file_name: &str, text: &str) -> Vec<String> {
    let ini = |section| split_args(&ini_value(text, section, "pythonpath").join("\n"));
    let mut out = match file_name {
        "pytest.ini" | ".pytest.ini" | "tox.ini" => ini("[pytest]"),
        "setup.cfg" => ini("[tool:pytest]"),
        "pyproject.toml" => toml_pytest_option(text, "pythonpath"),
        _ => Vec::new(),
    };
    out.truncate(MAX_PLUGINS);
    out
}

/// The directories the packages of the project that `file_name` declares
/// may be imported from, relative to the file's directory: that directory
/// (`""`), its `src`, and those named literally in the setuptools, hatch
/// or uv settings. Empty for a file that declares no project.
pub(super) fn package_roots(file_name: &str, text: &str) -> Vec<String> {
    if !matches!(file_name, "pyproject.toml" | "setup.cfg" | "setup.py") {
        return Vec::new();
    }
    let mut out = vec![String::new(), "src".to_owned()];
    let mut add = |root: &str| {
        if out.len() < MAX_PLUGINS && !out.iter().any(|r| r == root) {
            out.push(root.to_owned());
        }
    };
    match file_name {
        "pyproject.toml" => {
            for (path, value) in toml_leaves(text) {
                let path: Vec<&str> = path.iter().map(String::as_str).collect();
                let strings = || literals(&value.chars().collect::<Vec<_>>(), false);
                match path.as_slice() {
                    ["tool", "setuptools", "packages", "find", "where"]
                    | ["tool", "hatch", "build", "sources" | "dev-mode-dirs"]
                    | ["tool", "hatch", "build", "targets", "wheel", "sources" | "dev-mode-dirs"]
                    | ["tool", "uv", "build-backend", "module-root"] => {
                        strings().iter().for_each(|dir| add(dir));
                    }
                    ["tool", "setuptools", "package-dir", package @ ..] if !package.is_empty() => {
                        for dir in strings() {
                            package_dir_root(&package.join("."), &dir)
                                .into_iter()
                                .for_each(&mut add);
                        }
                    }
                    ["tool", "hatch", "build", "packages"]
                    | ["tool", "hatch", "build", "targets", "wheel", "packages"] => {
                        for package in strings() {
                            let package = package.trim_end_matches('/');
                            add(package.rsplit_once('/').map_or("", |(dir, _)| dir));
                        }
                    }
                    _ => {}
                }
            }
        }
        "setup.cfg" => {
            for option in ["package_dir", "package-dir"] {
                for line in ini_value(text, "[options]", option) {
                    for (package, dir) in line.split(',').filter_map(|p| p.split_once('=')) {
                        package_dir_root(package.trim(), dir.trim())
                            .into_iter()
                            .for_each(&mut add);
                    }
                }
            }
            for line in ini_value(text, "[options.packages.find]", "where") {
                line.split(',').for_each(|dir| add(dir.trim()));
            }
        }
        _ => {
            for (at, name) in text.match_indices("package_dir").take(MAX_PLUGINS) {
                // `package_dir={...}` or `"package_dir": {...}`.
                let rest = text[at + name.len()..].trim_start_matches(['"', '\'']);
                let Some(dict) = rest
                    .trim_start()
                    .strip_prefix(['=', ':'])
                    .and_then(|r| r.trim_start().strip_prefix('{'))
                else {
                    continue;
                };
                for (package, dir) in entries(dict)
                    .into_iter()
                    .filter_map(|e| find_unquoted(e, ':'))
                {
                    if let (Some(package), Some(dir)) = (literal(package), literal(dir)) {
                        package_dir_root(&package, &dir)
                            .into_iter()
                            .for_each(&mut add);
                    }
                }
            }
            for name in ["find_packages", "find_namespace_packages"] {
                for (at, _) in text.match_indices(name).take(MAX_PLUGINS) {
                    let rest = text[at + name.len()..].trim_start();
                    let Some(args) = rest.strip_prefix('(') else {
                        continue;
                    };
                    for (i, arg) in entries(args).into_iter().enumerate() {
                        let dir = match find_unquoted(arg, '=') {
                            Some((key, value)) if key.trim() == "where" => literal(value),
                            None if i == 0 => literal(arg),
                            _ => None,
                        };
                        dir.iter().for_each(|dir| add(dir));
                    }
                }
            }
        }
    }
    out
}

/// The directory `package` is imported from when setuptools' `package-dir`
/// maps it to `dir`: `a.b` in `x/a/b` is imported from `x`, and `""` names
/// the root itself. `None` for a mapping that renames the package.
fn package_dir_root<'a>(package: &str, dir: &'a str) -> Option<&'a str> {
    if package.is_empty() {
        return Some(dir);
    }
    let rest = dir
        .trim_end_matches('/')
        .strip_suffix(package.replace('.', "/").as_str())?;
    if rest.is_empty() {
        Some(rest)
    } else {
        rest.strip_suffix('/')
    }
}

/// [`toml_items`] with the items of inline tables listed one by one.
fn toml_leaves(text: &str) -> Vec<(Vec<String>, &str)> {
    // No setting read here is deeper; stops at pathological nesting.
    const MAX_KEYS: usize = 8;
    let mut out = Vec::new();
    let mut stack = toml_items(text);
    stack.reverse();
    while let Some((path, value)) = stack.pop() {
        let Some(table) = value.strip_prefix('{') else {
            out.push((path, value));
            continue;
        };
        if path.len() >= MAX_KEYS {
            continue;
        }
        for (key, value) in entries(table)
            .into_iter()
            .rev()
            .filter_map(|e| find_unquoted(e, '='))
        {
            let mut path = path.clone();
            path.extend(toml_path(key));
            stack.push((path, value.trim()));
        }
    }
    out
}

/// The comma-separated entries of a TOML inline table or a Python dict or
/// argument list, from after its opening bracket up to the closing one (or
/// the end of a truncated file), without the comments before each.
fn entries(s: &str) -> Vec<&str> {
    // Every delimiter is ASCII, so byte offsets of them are char boundaries.
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut depth = 0usize;
    // Where the current entry starts, once something but space is seen.
    let mut start = None;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'#' => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            b')' | b']' | b'}' if depth == 0 => break,
            b',' if depth == 0 => {
                out.extend(start.take().map(|from| &s[from..i]));
                i += 1;
                continue;
            }
            c if c.is_ascii_whitespace() => {
                i += 1;
                continue;
            }
            _ => {}
        }
        start = start.or(Some(i));
        match b[i] {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b'"' | b'\'' => {
                i += string_len(&b[i..]);
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    out.extend(start.map(|from| &s[from..i]));
    out
}

/// The value of the Python expression `s` if it is one plain string
/// literal, maybe with a comment after it.
fn literal(s: &str) -> Option<String> {
    let s = s.trim_start();
    let s = s.strip_prefix(['r', 'R', 'u', 'U']).unwrap_or(s);
    if !s.starts_with(['"', '\'']) {
        return None;
    }
    let (string, rest) = s.split_at(string_len(s.as_bytes()));
    let rest = rest.trim_start();
    if !rest.is_empty() && !rest.starts_with('#') {
        return None;
    }
    literals(&string.chars().collect::<Vec<_>>(), false).pop()
}

/// Keep continuation lines separate for entry points.
fn ini_value<'a>(text: &'a str, section: &str, option: &str) -> Vec<&'a str> {
    let mut in_section = false;
    let mut value = Vec::new();
    let mut found = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if is_comment(trimmed) {
            continue;
        }
        let indented = line.starts_with(char::is_whitespace);
        if found {
            if trimmed.is_empty() {
                continue;
            }
            if indented {
                value.push(trimmed);
                continue;
            }
            break;
        }
        if trimmed.is_empty() || indented {
            continue;
        }
        if trimmed.starts_with('[') {
            // Both ini readers accept a comment after the header.
            let header = trimmed.split(['#', ';']).next().unwrap_or_default();
            in_section = header.trim_end() == section;
            continue;
        }
        if !in_section {
            continue;
        }
        if let Some((key, rest)) = trimmed.split_once(['=', ':']) {
            if key.trim().eq_ignore_ascii_case(option) {
                found = true;
                value.push(rest.trim());
            }
        }
    }
    value
}

/// The words of `option` in `[tool.pytest.ini_options]` or `[tool.pytest]`.
/// pytest splits a string like a shell, and takes an array's items as they are.
fn toml_pytest_option(text: &str, option: &str) -> Vec<String> {
    for (path, value) in toml_items(text) {
        let path: Vec<&str> = path.iter().map(String::as_str).collect();
        if matches!(
            path.as_slice(),
            ["tool", "pytest", key] | ["tool", "pytest", "ini_options", key] if *key == option
        ) {
            let lits = literals(&value.chars().collect::<Vec<_>>(), false);
            return if value.starts_with('[') {
                lits
            } else {
                split_args(&lits.concat())
            };
        }
    }
    Vec::new()
}

/// The `key = value` items of a TOML file: the full key path (table header
/// and key) and the raw value. A malformed header hides the items under it.
fn toml_items(text: &str) -> Vec<(Vec<String>, &str)> {
    let mut out = Vec::new();
    let mut table = Some(Vec::new());
    let mut rest = text.trim_start();
    while !rest.is_empty() {
        let line = rest.split('\n').next().unwrap_or_default();
        let mut end = line.len();
        if line.starts_with('[') {
            let header = find_unquoted(line, '#').map_or(line, |(before, _)| before);
            table = header
                .trim_end()
                .strip_prefix('[')
                .and_then(|h| h.strip_suffix(']'))
                .map(toml_path);
        } else if line.starts_with('#') {
            // Skip the comment.
        } else if let Some((key, _)) = find_unquoted(line, '=') {
            let value = &rest[key.len() + 1..];
            let len = toml_value_len(value);
            if let Some(table) = &table {
                let mut path = table.clone();
                path.extend(toml_path(key));
                out.push((path, value[..len].trim()));
            }
            end = key.len() + 1 + len;
        }
        rest = rest[end..].trim_start();
    }
    out
}

/// Split `s` at the first `sep` outside a quoted key.
fn find_unquoted(s: &str, sep: char) -> Option<(&str, &str)> {
    let mut quote = None;
    let mut chars = s.char_indices();
    while let Some((i, c)) = chars.next() {
        match quote {
            Some('"') if c == '\\' => {
                chars.next();
            }
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == sep => return Some((&s[..i], &s[i + c.len_utf8()..])),
            None if c == '"' || c == '\'' => quote = Some(c),
            None => {}
        }
    }
    None
}

/// The parts of a dotted TOML key, without their quotes.
fn toml_path(mut key: &str) -> Vec<String> {
    let mut out = Vec::new();
    loop {
        let split = find_unquoted(key, '.');
        let part = split.map_or(key, |(part, _)| part).trim();
        out.push(part.trim_matches(['"', '\'']).to_owned());
        match split {
            Some((_, rest)) => key = rest,
            None => return out,
        }
    }
}

/// The length of the TOML value `s` starts with: up to the first newline
/// outside brackets and multi-line strings.
fn toml_value_len(s: &str) -> usize {
    // Every delimiter is ASCII, so byte offsets of them are char boundaries.
    let b = s.as_bytes();
    let mut depth = 0usize;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\n' if depth == 0 => return i,
            b'[' | b'{' => depth += 1,
            b']' | b'}' => depth = depth.saturating_sub(1),
            b'#' => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            b'"' | b'\'' => {
                i += string_len(&b[i..]);
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    b.len()
}

/// The length of the string literal `b` starts with, quotes included. A
/// one-line string left open ends before the newline.
fn string_len(b: &[u8]) -> usize {
    let q = b[0];
    let triple = b.starts_with(&[q; 3]);
    let mut i = if triple { 3 } else { 1 };
    while i < b.len() {
        if q == b'"' && b[i] == b'\\' {
            i += 2;
        } else if triple && b[i..].starts_with(&[q; 3]) {
            i += 3;
            // Up to two more quotes belong to the string.
            i += b[i..].iter().take(2).take_while(|&&c| c == q).count();
            break;
        } else if !triple && b[i] == q {
            i += 1;
            break;
        } else if !triple && b[i] == b'\n' {
            break;
        } else {
            i += 1;
        }
    }
    i.min(b.len())
}

/// The string literals of a TOML string or array value (`"…"`, `'…'`, and
/// the triple-quoted forms), up to the array's closing `]`.
/// With `all`, scan the entire input regardless of delimiters.
fn literals(src: &[char], all: bool) -> Vec<String> {
    let mut out = Vec::new();
    let array = !all && src.first() == Some(&'[');
    let mut i = 0;
    while i < src.len() {
        let c = src[i];
        if c == '"' || c == '\'' {
            let triple = src.get(i + 1) == Some(&c) && src.get(i + 2) == Some(&c);
            let quote_len = if triple { 3 } else { 1 };
            let mut j = i + quote_len;
            let mut lit = String::new();
            while j < src.len() {
                if c == '"' && src[j] == '\\' {
                    if let Some(&n) = src.get(j + 1) {
                        lit.push(match n {
                            'n' => '\n',
                            't' => '\t',
                            'r' => '\r',
                            _ => n,
                        });
                    }
                    j += 2;
                    continue;
                }
                if src[j] == c
                    && (!triple || (src.get(j + 1) == Some(&c) && src.get(j + 2) == Some(&c)))
                {
                    break;
                }
                if !triple && src[j] == '\n' {
                    break;
                }
                lit.push(src[j]);
                j += 1;
            }
            i = j + quote_len;
            // `""""` closes a string that ends in a quote.
            for _ in 0..2 {
                if triple && src.get(i) == Some(&c) {
                    lit.push(c);
                    i += 1;
                }
            }
            out.push(lit);
            if !all && !array {
                break;
            }
            continue;
        }
        if c == '#' {
            while i < src.len() && src[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == ']' && array {
            break;
        }
        if !all && !array && !c.is_whitespace() {
            break;
        }
        i += 1;
    }
    out
}

fn is_dotted(spec: &str) -> bool {
    !spec.is_empty()
        && spec.split('.').all(|part| {
            let mut chars = part.chars();
            chars.next().is_some_and(|c| c.is_alphabetic() || c == '_')
                && chars.all(|c| c.is_alphanumeric() || c == '_')
        })
}

/// Split `value` into words like Python's `shlex.split`. pytest rejects an
/// unterminated quote or escape: then split at whitespace and drop quotes.
fn split_args(value: &str) -> Vec<String> {
    shell_words(value).unwrap_or_else(|| {
        value
            .split_whitespace()
            .map(|w| w.trim_matches(['"', '\'']).to_owned())
            .collect()
    })
}

fn shell_words(value: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut word: Option<String> = None;
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if matches!(c, ' ' | '\t' | '\r' | '\n') {
            out.extend(word.take());
            continue;
        }
        let word = word.get_or_insert_with(String::new);
        match c {
            '\\' => word.push(chars.next()?),
            '\'' | '"' => loop {
                match chars.next()? {
                    q if q == c => break,
                    '\\' if c == '"' => {
                        let next = chars.next()?;
                        if !matches!(next, '"' | '\\') {
                            word.push('\\');
                        }
                        word.push(next);
                    }
                    other => word.push(other),
                }
            },
            _ => word.push(c),
        }
    }
    out.extend(word);
    Some(out)
}

fn specs(words: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut words = words.iter();
    while let Some(word) = words.next() {
        if out.len() >= MAX_PLUGINS {
            break;
        }
        let Some(glued) = word.strip_prefix("-p") else {
            continue;
        };
        let spec = if glued.is_empty() {
            words.next().map_or("", |w| w.trim())
        } else {
            glued.trim()
        };
        if !spec.starts_with("no:") && is_dotted(spec) {
            out.push(spec.to_owned());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_plugin_specs() {
        let cases: &[(&str, &str, &[&str])] = &[
            ("pytest.ini", "[pytest]\naddopts = -p a.b -q\n", &["a.b"]),
            (".pytest.ini", "[pytest]\nAddOpts: -pa -p b\n", &["a", "b"]),
            ("tox.ini", "[tox]\n[pytest]\naddopts = -p x\n", &["x"]),
            ("setup.cfg", "[tool:pytest]\naddopts = -p x.y\n", &["x.y"]),
            ("setup.cfg", "[pytest]\naddopts = -p x\n", &[]),
            ("pytest.ini", "[tool:pytest]\naddopts = -p x\n", &[]),
            ("pytest.ini", "[pytest]\naddopts = -p \"q\" -p 'r'\n", &["q", "r"]),
            (
                "pytest.ini",
                "[pytest]\naddopts =\n    # c\n    -p one\n    ; c\n    -ptwo\nother = 1\n",
                &["one", "two"],
            ),
            ("pytest.ini", "[pytest]\naddopts = -p one\nfoo = -p two\n", &["one"]),
            ("pytest.ini", "[pytest]\naddopts = -p no:cacheprovider -p ok\n", &["ok"]),
            ("pytest.ini", "[pytest]\naddopts = -p ../x -p a/b -p =x -p ..\n", &[]),
            ("pytest.ini", "[pytest]\naddopts = -q -p\n", &[]),
            ("pytest.ini", "[pytest]\naddopts = --pdb -p é.ü\n", &["é.ü"]),
            ("pytest.ini", "[pytest]\n# é ✓\naddopts = ✓ -p x ✓\n", &["x"]),
            (
                "pyproject.toml",
                "[tool.pytest.ini_options]\naddopts = \"-p a.b -q\"\n",
                &["a.b"],
            ),
            (
                "pyproject.toml",
                "[tool.pytest.ini_options]\naddopts = ['-p', 'a', \"-pb\"]\n",
                &["a", "b"],
            ),
            (
                "pyproject.toml",
                "[tool.pytest.ini_options]\naddopts = [\n  \"-p\", # note ]\n  \"a.b\",\n  \"-q\",\n]\nother = \"-p z\"\n",
                &["a.b"],
            ),
            (
                "pyproject.toml",
                "[tool.pytest]\naddopts = \"\"\"\n-p x\n-p y\n\"\"\"\n",
                &["x", "y"],
            ),
            (
                "pyproject.toml",
                "[tool.other]\naddopts = \"-p x\"\n",
                &[],
            ),
            ("pyproject.toml", "[tool.pytest.ini_options]\naddopts = \"-p\"\n", &[]),
            ("pyproject.toml", "[tool.pytest.ini_options]\naddopts = [\"é\", \"-p\n", &[]),
            ("pyproject.toml", "[tool.pytest.ini_options]\naddopts = \"\"\"-p x", &["x"]),
            ("other.ini", "[pytest]\naddopts = -p x\n", &[]),
            // Shapes the property test below covers; most were bugs.
            ("pytest.ini", "[pytest] # note\naddopts = -p x\n", &["x"]),
            ("setup.cfg", "[tool:pytest] ; note ]\naddopts = -p x\n", &["x"]),
            ("pytest.ini", "[pytest]\naddopts = -p\"x\"\n", &["x"]),
            ("pytest.ini", "[pytest]\naddopts = -k \"a -p\" -p x\n", &["x"]),
            ("pytest.ini", "[pytest]\naddopts = -k \"a -p b\"\n", &[]),
            ("pytest.ini", "[pytest]\naddopts = -k \"a \\\" -p b\"\n", &[]),
            ("pytest.ini", "[pytest]\naddopts = -k a\\ -p -p b\n", &["b"]),
            ("pytest.ini", "[pytest]\naddopts = -k \"a -p x\n", &["x"]),
            ("pyproject.toml", "[tool.pytest]\naddopts = \"-q\\n-p x\"\n", &["x"]),
            ("pyproject.toml", "[tool.pytest]\naddopts = [\"-p x\"]\n", &["x"]),
            ("pyproject.toml", "[tool.pytest]\naddopts = [\"it's\", \"-p\", \"x\"]\n", &["x"]),
            ("pyproject.toml", "[tool.pytest]\naddopts = [\"-k\", \"a -p b\"]\n", &[]),
            ("pyproject.toml", "[tool.pytest]\naddopts = [\"\"\"a\"\"\"\", \"-p\", \"x\"]\n", &["x"]),
            ("pyproject.toml", "[tool.pytest]\nm = [\n  ['a'],\n]\naddopts = \"-p x\"\n", &["x"]),
            ("pyproject.toml", "[tool.pytest]\nm = \"\"\"\naddopts = '-p y'\n\"\"\"\naddopts = \"-p x\"\n", &["x"]),
            ("pyproject.toml", "[tool.a]\nm = '''\n[tool.pytest]\naddopts = \"-p y\"\n'''\n", &[]),
            ("pyproject.toml", "[ tool.pytest ]\naddopts = \"-p x\"\n", &["x"]),
            ("pyproject.toml", "[tool.pytest]\n\"addopts\" = \"-p x\"\n", &["x"]),
            ("pyproject.toml", "[tool]\npytest.ini_options.addopts = \"-p x\"\n", &["x"]),
        ];
        for (name, text, want) in cases {
            assert_eq!(addopts_plugins(name, text), *want, "{name}: {text:?}");
        }
    }

    #[test]
    fn caps_the_number_of_specs() {
        let value: String = (0..MAX_PLUGINS + 50).map(|i| format!(" -p m{i}")).collect();
        let got = addopts_plugins("pytest.ini", &format!("[pytest]\naddopts ={value}\n"));
        assert_eq!(got.len(), MAX_PLUGINS);
    }

    #[test]
    fn reads_pythonpath() {
        let many = format!("[pytest]\npythonpath ={}\n", " x".repeat(MAX_PLUGINS + 9));
        assert_eq!(pythonpath("pytest.ini", &many).len(), MAX_PLUGINS);
        let cases: &[(&str, &str, &[&str])] = &[
            (
                "pytest.ini",
                "[pytest]\npythonpath = src lib/x\n",
                &["src", "lib/x"],
            ),
            (".pytest.ini", "[pytest]\npythonpath = .\n", &["."]),
            (
                "tox.ini",
                "[pytest]\npythonpath =\n  # note\n  a\n  'b c'\n",
                &["a", "b c"],
            ),
            ("setup.cfg", "[tool:pytest]\npythonpath = ../a\n", &["../a"]),
            ("setup.cfg", "[pytest]\npythonpath = a\n", &[]),
            (
                "pyproject.toml",
                "[tool.pytest.ini_options]\npythonpath = \"a b\"\n",
                &["a", "b"],
            ),
            (
                "pyproject.toml",
                "[tool.pytest.ini_options]\npythonpath = [\n  \"a b\", # c\n  'd',\n]\n",
                &["a b", "d"],
            ),
            (
                "pyproject.toml",
                "[tool.pytest]\naddopts = '-q'\npythonpath = ['a']\n",
                &["a"],
            ),
            ("pyproject.toml", "[tool.other]\npythonpath = ['a']\n", &[]),
            (
                "pyproject.toml",
                "[tool.pytest]\npythonpath = ['a', 'b",
                &["a", "b"],
            ),
            ("setup.py", "pythonpath = 'a'", &[]),
        ];
        for (name, text, want) in cases {
            assert_eq!(pythonpath(name, text), *want, "{name}: {text:?}");
        }
    }

    #[test]
    fn reads_package_roots() {
        assert!(package_roots("pytest.ini", "[pytest]\n").is_empty());
        // The roots besides the project's directory and its `src`.
        let cases: &[(&str, &str, &[&str])] = &[
            ("pyproject.toml", "", &[]),
            // setuptools
            ("pyproject.toml", "[tool.setuptools.packages.find]\nwhere = ['a', \"../b\"] # c\n", &["a", "../b"]),
            ("pyproject.toml", "[tool.setuptools]\npackages.find.where = ['a']\n", &["a"]),
            ("pyproject.toml", "[tool.setuptools]\npackages = {find = {exclude = ['x'], where = ['a']}}\n", &["a"]),
            ("pyproject.toml", "[tool.setuptools.packages]\nfind = {where = ['a'", &["a"]),
            ("pyproject.toml", "[tool.setuptools]\npackages = ['a']\n", &[]),
            ("pyproject.toml", "[tool.setuptools.package-dir]\n'' = 'a'\n\"x.y\" = 'b/x/y'\nz = 'z'\nq = 'other'\nk = 'sock'\n", &["a", "b"]),
            ("pyproject.toml", "[tool.setuptools]\npackage-dir = {\"\" = \"a\", x = 'b/x/'}\n", &["a", "b"]),
            // hatch
            ("pyproject.toml", "[tool.hatch.build.targets.wheel]\npackages = ['a/foo', 'bar', 'b/c/d/']\nsources = ['e']\n", &["a", "b/c", "e"]),
            ("pyproject.toml", "[tool.hatch.build]\npackages = ['a/foo']\ndev-mode-dirs = ['b']\n", &["a", "b"]),
            ("pyproject.toml", "[tool.hatch.build.targets.sdist]\npackages = ['a/foo']\n", &[]),
            // uv
            ("pyproject.toml", "[tool.uv.build-backend]\nmodule-root = 'a'\n", &["a"]),
            ("pyproject.toml", "[tool.uv]\nbuild-backend = { module-root = 'a' }\n", &["a"]),
            ("pyproject.toml", "[tool.uv.build-backend]\n# module-root = 'a'\n", &[]),
            ("setup.cfg", "[options]\npackage_dir =\n  = a\n  # = c\n  x.y = b/x/y\n", &["a", "b"]),
            ("setup.cfg", "[options]\npackage_dir = =a, x=b/x, y=z\n", &["a", "b"]),
            ("setup.cfg", "[options.packages.find]\nwhere = a\n", &["a"]),
            ("setup.cfg", "[other]\nwhere = a\npackage_dir = =a\n", &[]),
            ("setup.py", "setup(\n  package_dir = {\n    # it's {\n    '': 'a', # )\n    \"x.y\": r\"b/x/y\",\n  },\n  k={'': 'no'},\n)", &["a", "b"]),
            ("setup.py", "args = {'package_dir': {'': 'a'}}", &["a"]),
            ("setup.py", "setup(package_dir={'': A, 'x': 'b/' + x, y: 'y', '': f'{z}'})", &[]),
            ("setup.py", "setup(package_dir={'': 'a'", &["a"]),
            ("setup.py", "setup(packages=find_packages('a', exclude=['x']))", &["a"]),
            ("setup.py", "find_packages(exclude=['x'], where='a') + find_namespace_packages(where=\"b\")", &["a", "b"]),
            ("setup.py", "from setuptools import find_packages\nfind_packages() + find_packages(HERE) + find_packages(exclude='x') + find_packages('a' + b)", &[]),
            ("setup.py", "find_packages('é", &["é"]),
        ];
        for (name, text, want) in cases {
            let got = package_roots(name, text);
            assert_eq!(got[..2], ["", "src"], "{name}: {text:?}");
            assert_eq!(got[2..], **want, "{name}: {text:?}");
        }
    }

    #[test]
    fn reads_entry_points() {
        for prefix in [
            "project.entry-points",
            "tool.poetry.plugins",
            "tool.flit.entrypoints",
        ] {
            for group in ["pytest11", "'pytest11'", "\"pytest11\""] {
                let text =
                    format!("[{prefix}.{group}]\na = 'é.x:obj [extra]'\nb = \"m.y [extras]\"");
                assert_eq!(entry_point_plugins("pyproject.toml", &text), ["é.x", "m.y"]);
            }
        }
        let cases: &[(&str, &str, &[&str])] = &[
            ("pyproject.toml", "[project.entry-points]\npytest11 = { a = 'm.x', b = \"m.y:obj\" }", &["m.x", "m.y"]),
            ("pyproject.toml", "[project.scripts]\na = 'x'\n[project.entry-points.console_scripts]\nb = 'y'", &[]),
            ("pyproject.toml", "[project.entry-points.pytest11]\na = '../x'\nb =\nc = ''\nd = 'bad-name", &[]),
            ("pyproject.toml", "[project.entry-points.pytest11\na = 'x'", &[]),
            ("setup.cfg", "[options.entry_points]\npytest11 =\n  a = m.a\n  # ignored\n  b = m.b:obj\nconsole_scripts = c = skip", &["m.a", "m.b"]),
            ("setup.cfg", "[options.entry_points]\npytest11 = a = m.a [extra]", &["m.a"]),
            ("setup.cfg", "[other]\npytest11 = a = m.a", &[]),
            ("setup.py", "{'console_scripts':['x=y'], 'pytest11':['a = é.x', 'b=m.y:obj','c=']}", &["é.x", "m.y"]),
            ("setup.py", "{'console_scripts':['x=y']}", &[]),
            // Shapes the property test below covers; most were bugs.
            ("setup.cfg", "[options.entry_points] ; note\npytest11 =\n  a = m.a", &["m.a"]),
            ("pyproject.toml", "[tool.poetry.plugins]\npytest11 = { a = 'm.x' }", &["m.x"]),
            ("pyproject.toml", "[tool.flit.entrypoints]\n'pytest11' = { a = 'm.x' }", &["m.x"]),
            ("pyproject.toml", "[project.entry-points]\npytest11 = {\n  a = 'm.x',\n}", &["m.x"]),
            ("pyproject.toml", "[project.entry-points]\npytest11.a = 'm.x'", &["m.x"]),
            ("pyproject.toml", "[project.entry-points.pytest11]\n\"a = 'b'\" = 'm.x'", &["m.x"]),
            ("pyproject.toml", "[project]\nd = \"\"\"\n[project.entry-points.pytest11]\na = 'y'\n\"\"\"", &[]),
        ];
        for &(name, text, expected) in cases {
            assert_eq!(entry_point_plugins(name, text), expected, "{text}");
        }
        let text = format!(
            "[options.entry_points]\npytest11 =\n{}",
            "  a = m.x\n".repeat(MAX_PLUGINS + 1)
        );
        assert_eq!(entry_point_plugins("setup.cfg", &text).len(), MAX_PLUGINS);
    }
}

/// Render config files from a model and expect exactly the model's plugins.
#[cfg(test)]
mod property {
    use super::*;
    use proptest::{
        prelude::*,
        sample::{select, Index},
        test_runner::{Config, RngSeed, TestRunner},
    };
    use std::{cell::RefCell, collections::BTreeMap};

    // 256 cases take well under 20 seconds in a debug build.
    fn config() -> Config {
        let env = Config::default();
        Config {
            cases: env.cases.max(256),
            rng_seed: match env.rng_seed {
                RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
                fixed => fixed,
            },
            failure_persistence: None,
            ..env
        }
    }

    /// Module names that must be found. Every name that must not is `decoy`.
    fn module() -> impl Strategy<Value = &'static str> {
        select(vec!["a.b", "_x", "é.ü", "plug", "p", "c1.d_2.e"])
    }

    #[derive(Clone, Debug)]
    enum Arg {
        Plugin(&'static str, usize),
        No(&'static str, bool),
        Noise(usize),
    }

    fn args() -> impl Strategy<Value = Vec<Arg>> {
        let arg = prop_oneof![
            3 => (module(), 0usize..6).prop_map(|(m, style)| Arg::Plugin(m, style)),
            1 => (module(), any::<bool>()).prop_map(|(m, glued)| Arg::No(m, glued)),
            2 => (0usize..6).prop_map(Arg::Noise),
        ];
        prop::collection::vec(arg, 0..7)
    }

    fn plugins(args: &[Arg]) -> Vec<&'static str> {
        args.iter()
            .filter_map(|a| match a {
                Arg::Plugin(m, _) => Some(*m),
                _ => None,
            })
            .collect()
    }

    /// The argument as written in a string that pytest splits like a shell.
    fn shell(arg: &Arg) -> String {
        match arg {
            Arg::Plugin(m, style) => match style {
                0 => format!("-p {m}"),
                1 => format!("-p{m}"),
                2 => format!("-p \"{m}\""),
                3 => format!("-p'{m}'"),
                4 => format!("\"-p\" {m}"),
                _ => format!("-p\"{m}\""),
            },
            Arg::No(m, true) => format!("-pno:{m}"),
            Arg::No(m, false) => format!("-p no:{m}"),
            Arg::Noise(n) => [
                "-q",
                "--pdb",
                "-k \"a -p decoy\"",
                "-m 'not -p'",
                r#"-k "a \" -p decoy""#,
                r"-k a\ -p",
            ][*n]
                .to_owned(),
        }
    }

    /// The argument as the items of a TOML array, which pytest doesn't split.
    fn items(arg: &Arg) -> Vec<String> {
        let words: &[&str] = match arg {
            Arg::Plugin(m, style) => match style % 3 {
                0 => &["-p", m],
                1 => return vec![format!("-p{m}")],
                _ => return vec![format!("-p {m}")],
            },
            Arg::No(m, true) => return vec![format!("-pno:{m}")],
            Arg::No(m, false) => return vec!["-p".into(), format!("no:{m}")],
            Arg::Noise(n) => [
                &["-q"][..],
                &["--pdb"],
                &["-k", "a -p decoy"],
                &["it's"],
                &["[\\\"#"],
                &["-k", "a\n-p decoy"],
            ][*n],
        };
        words.iter().map(|w| w.to_string()).collect()
    }

    /// Layout choices, one bit each.
    #[derive(Clone, Copy, Debug)]
    struct Bits(u32);

    impl Bits {
        fn on(self, bit: u32) -> bool {
            self.0 >> bit & 1 == 1
        }
        fn pick<'a>(self, bit: u32, off: &'a str, on: &'a str) -> &'a str {
            if self.on(bit) {
                on
            } else {
                off
            }
        }
        fn text(self, bit: u32, on: &str) -> String {
            self.pick(bit, "", on).to_owned()
        }
        /// Bits 0 to 3 add decoys in every renderer.
        fn decoys(self) -> bool {
            self.0 & 0xf != 0
        }
    }

    /// `option` with one entry per line, or all on one line if `inline`.
    fn ini_option(option: &str, entries: &[String], inline: bool, b: Bits) -> String {
        let mut s = format!("{option}{}", b.pick(4, " = ", ":"));
        if inline {
            return s + &entries.join(" ") + "\n";
        }
        for (i, entry) in entries.iter().enumerate() {
            if i > 0 || b.on(5) {
                s += "\n";
                s += &b.text(6, "    # -p decoy\n; k = decoy\n");
                s += &b.text(7, "\n");
                s += b.pick(8, "    ", "\t");
            }
            s += entry;
        }
        s + "\n"
    }

    /// `body` in `section`, with other sections and options around it.
    fn ini_file(section: &str, wrong: &str, option: &str, body: &str, b: Bits) -> String {
        let decoy = format!("{option} = -p decoy\n    k = decoy\n");
        let mut s = b.text(0, &format!("[{wrong}]\n{decoy}\n[other]\n{decoy}"));
        s += &format!("[{section}]{}\n", b.pick(9, "", " # note"));
        s += &b.text(1, &format!("# {option} = -p decoy\nfoo = -p decoy\n"));
        s += &b.text(2, &format!("multi =\n    m: x\n    {decoy}"));
        s += body;
        s += &b.text(3, &format!("bar = -p decoy\n[last]\n{decoy}"));
        s
    }

    fn ini_addopts(name: &str, args: &[Arg], b: Bits) -> String {
        let (section, wrong) = match name {
            "setup.cfg" => ("tool:pytest", "pytest"),
            _ => ("pytest", "tool:pytest"),
        };
        let entries: Vec<String> = args.iter().map(shell).collect();
        let body = ini_option("addopts", &entries, b.on(10), b);
        ini_file(section, wrong, "addopts", &body, b)
    }

    /// A TOML basic string.
    fn basic(s: &str) -> String {
        let s = s.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{}\"", s.replace('\n', "\\n").replace('\t', "\\t"))
    }

    /// A TOML literal string if `s` can be one and `literal` asks for it.
    fn quoted(s: &str, literal: bool) -> String {
        if literal && !s.contains(['\'', '\n']) {
            format!("'{s}'")
        } else {
            basic(s)
        }
    }

    const TOML_FORMATS: [&str; 5] = ["basic", "literal", "multi-line", "raw multi-line", "array"];

    /// `None` if a literal string can't hold the arguments.
    fn toml_value(format: &str, args: &[Arg], b: Bits) -> Option<String> {
        let words: Vec<String> = args.iter().map(shell).collect();
        Some(match format {
            "basic" => basic(&words.join(b.pick(4, b.pick(5, " ", "\t"), "\n"))),
            "literal" => {
                let text = words.join(" ");
                if text.contains('\'') {
                    return None;
                }
                quoted(&text, true)
            }
            "multi-line" => {
                let text = words.join("\n").replace('\\', "\\\\");
                let text = match b.on(4) {
                    true => text.replace('"', "\\\""),
                    false => text,
                };
                format!("\"\"\"{}{text}\n\"\"\"", b.pick(5, "", "\n"))
            }
            "raw multi-line" => format!("'''\n{}\n'''", words.join("\n")),
            _ => {
                let words: Vec<String> = args
                    .iter()
                    .flat_map(items)
                    .map(|w| quoted(&w, b.on(4)))
                    .collect();
                if b.on(5) {
                    let sep = b.pick(6, ",\n  ", ", # ] '-p', 'decoy' \"\n  # -p decoy\n  ");
                    format!(
                        "[\n  {}{}\n]",
                        words.join(sep),
                        b.text(7, if words.is_empty() { "" } else { "," })
                    )
                } else {
                    format!("[{}]", words.join(", "))
                }
            }
        })
    }

    /// `body` under `header`, with decoys for `key` in and around it.
    fn toml_file(header: &str, key: &str, body: &str, b: Bits) -> String {
        let fake = format!("{header}\n{key} = '-p decoy'\nk = 'decoy'\n");
        let decoy = format!("{key} = \"-p decoy\"\nk = \"decoy\"\n");
        let mut s = b.text(
            0,
            &format!("[tool.other]\n{decoy}doc = \"\"\"\n{fake}\"\"\"\nraw = '''\n{fake}'''\n"),
        );
        s += &format!("{header}{}\n", b.pick(9, "", " # note ]"));
        s += &b.text(1, &format!("# {key} = '-p decoy'\n"));
        s += body;
        s += b.pick(10, "\n", " # '-p decoy' k = 'decoy'\n");
        s += &b.text(3, &format!("[tool.last]\n{decoy}[[tool.list]]\n{decoy}"));
        s
    }

    fn toml_addopts_file(format: &str, args: &[Arg], header: usize, b: Bits) -> Option<String> {
        let (header, prefix) = [
            ("[tool.pytest.ini_options]", ""),
            ("[tool.pytest]", ""),
            ("[ tool . \"pytest\" ]", ""),
            ("[tool.\"pytest\".'ini_options']", ""),
            ("[tool]", "pytest.'ini_options' . "),
        ][header];
        // Other keys of the same table.
        let mut body = b.text(
            2,
            "foo = \"-p decoy\"\n\"a=b\" = '-p decoy'\nnested = [\n  ['x'],\n  [\"-p\", \"decoy\"],\n]\nm = \"\"\"\naddopts = '-p decoy'\n\"\"\"\n",
        );
        body += &format!(
            "{prefix}{} = {}",
            b.pick(11, "addopts", "\"addopts\""),
            toml_value(format, args, b)?
        );
        Some(toml_file(header, "addopts", &body, b))
    }

    type Entry = (&'static str, &'static str);

    fn entries() -> impl Strategy<Value = Vec<Entry>> {
        let suffix = select(vec!["", ":obj", ":obj.attr", ":obj [extra]", " [a, b]"]);
        prop::collection::vec((module(), suffix), 0..6)
    }

    fn setup_cfg_entries(entries: &[Entry], b: Bits) -> String {
        let lines: Vec<String> = entries
            .iter()
            .enumerate()
            .map(|(i, (m, suffix))| format!("k{i}{}{m}{suffix}", b.pick(11, " = ", "=")))
            .collect();
        let body = ini_option("pytest11", &lines, false, b);
        ini_file("options.entry_points", "entry_points", "pytest11", &body, b)
    }

    const PREFIXES: [&str; 3] = [
        "project.entry-points",
        "tool.poetry.plugins",
        "tool.flit.entrypoints",
    ];

    fn toml_entries(prefix: &str, table: bool, entries: &[Entry], b: Bits) -> String {
        let group = b.pick(4, "pytest11", b.pick(5, "\"pytest11\"", "'pytest11'"));
        let value = |m: &str, suffix: &str| quoted(&format!("{m}{suffix}"), b.on(6));
        if table {
            let mut body = b.text(2, "# k = 'decoy'\n");
            for (i, (m, suffix)) in entries.iter().enumerate() {
                let key = match b.on(7) {
                    true => format!("\"k.{i} = 'x'\""),
                    false => format!("k{i}"),
                };
                body += &format!("{key} = {}\n", value(m, suffix));
            }
            return toml_file(&format!("[{prefix}.{group}]"), "pytest11", &body, b);
        }
        let pairs: Vec<String> = entries
            .iter()
            .enumerate()
            .map(|(i, (m, suffix))| format!("k{i} = {}", value(m, suffix)))
            .collect();
        let mut body = b.text(2, "scripts = { k = 'decoy' }\n");
        body += &match b.on(8) {
            // TOML 1.1 allows newlines and comments here.
            true => format!("{group} = {{\n  {} # 'decoy' }}\n}}", pairs.join(",\n  ")),
            false => format!("{group} = {{ {} }}", pairs.join(", ")),
        };
        toml_file(&format!("[{prefix}]"), "other", &body, b)
    }

    /// Cases seen per file kind and format.
    #[derive(Default)]
    struct Seen(RefCell<BTreeMap<String, u32>>);

    impl Seen {
        fn add(&self, what: impl Into<String>, reached: bool) {
            *self.0.borrow_mut().entry(what.into()).or_default() += u32::from(reached);
        }
        /// A generator that stops reaching the code must fail the test.
        fn check(self, kinds: usize) {
            let seen = self.0.into_inner();
            assert_eq!(seen.len(), kinds, "{seen:?}");
            let min = config().cases / 16;
            assert!(seen.values().all(|&n| n >= min), "below {min}: {seen:?}");
        }
    }

    fn check(
        read: fn(&str, &str) -> Vec<String>,
        name: &str,
        text: &str,
        want: &[&str],
    ) -> Result<(), TestCaseError> {
        prop_assert_eq!(read(name, text), want, "{}:\n{}", name, text);
        let crlf = text.replace('\n', "\r\n");
        prop_assert_eq!(read(name, &crlf), want, "CRLF {}:\n{}", name, text);
        Ok(())
    }

    #[test]
    fn addopts_match_model() {
        let seen = Seen::default();
        let cases = (args(), 0usize..5, any::<u32>().prop_map(Bits));
        TestRunner::new(config())
            .run(&cases, |(args, header, b)| {
                let want = plugins(&args);
                for name in &CONFIG_FILES[..4] {
                    seen.add(*name, !want.is_empty());
                    let text = ini_addopts(name, &args, b);
                    check(addopts_plugins, name, &text, &want)?;
                }
                for format in TOML_FORMATS {
                    let text = toml_addopts_file(format, &args, header, b);
                    seen.add(format, text.is_some() && !want.is_empty());
                    if let Some(text) = text {
                        check(addopts_plugins, "pyproject.toml", &text, &want)?;
                    }
                }
                seen.add("decoys", b.decoys());
                Ok(())
            })
            .unwrap();
        seen.check(4 + TOML_FORMATS.len() + 1);
    }

    #[test]
    fn entry_points_match_model() {
        let seen = Seen::default();
        let cases = (entries(), any::<u32>().prop_map(Bits));
        TestRunner::new(config())
            .run(&cases, |(entries, b)| {
                let want: Vec<&str> = entries.iter().map(|e| e.0).collect();
                seen.add("setup.cfg", !want.is_empty());
                let text = setup_cfg_entries(&entries, b);
                check(entry_point_plugins, "setup.cfg", &text, &want)?;
                for prefix in PREFIXES {
                    for table in [true, false] {
                        seen.add(format!("{prefix} {table}"), !want.is_empty());
                        let text = toml_entries(prefix, table, &entries, b);
                        check(entry_point_plugins, "pyproject.toml", &text, &want)?;
                    }
                }
                seen.add("decoys", b.decoys());
                Ok(())
            })
            .unwrap();
        seen.check(1 + 2 * PREFIXES.len() + 1);
    }

    fn token() -> impl Strategy<Value = &'static str> {
        select(vec![
            "[",
            "]",
            "{",
            "}",
            "\"",
            "'",
            "\"\"\"",
            "'''",
            "\\",
            "#",
            ";",
            "=",
            ":",
            ",",
            ".",
            "-p",
            "no:",
            "addopts",
            "pytest11",
            "é",
            "\r",
            "\n",
            " ",
            "x",
            "[pytest]\n",
            "[tool:pytest]\n",
            "[tool.pytest]\n",
            "[options.entry_points]\n",
            "[project.entry-points]\n",
        ])
    }

    /// The char boundary of `s` that `at` selects.
    fn boundary(s: &str, at: &Index) -> usize {
        let n = at.index(s.chars().count() + 1);
        s.char_indices().nth(n).map_or(s.len(), |(i, _)| i)
    }

    #[test]
    fn never_panics() {
        let soup = prop::collection::vec(token(), 0..40).prop_map(|t| t.concat());
        let edit = (0u8..3, any::<Index>(), any::<Index>(), token());
        let cases = (
            (args(), entries(), 0usize..5, any::<u32>().prop_map(Bits)),
            soup,
            prop::collection::vec(edit, 1..5),
        );
        let found = Seen::default();
        TestRunner::new(config())
            .run(&cases, |((args, entries, header, b), soup, edits)| {
                let mut texts = vec![
                    ini_addopts("pytest.ini", &args, b),
                    ini_addopts("setup.cfg", &args, b),
                    setup_cfg_entries(&entries, b),
                    format!("setup(entry_points={{'pytest11': ['k = {soup}', 'j=m']}})"),
                    soup,
                ];
                texts.extend(
                    TOML_FORMATS
                        .iter()
                        .filter_map(|f| toml_addopts_file(f, &args, header, b)),
                );
                for prefix in PREFIXES {
                    texts.push(toml_entries(prefix, b.on(12), &entries, b));
                }
                let mut any = false;
                for mut text in texts {
                    for (op, from, to, token) in &edits {
                        let (x, y) = (boundary(&text, from), boundary(&text, to));
                        match op {
                            0 => text.truncate(x.max(y)),
                            1 => text.replace_range(x.min(y)..x.max(y), ""),
                            _ => text.insert_str(x, token),
                        }
                    }
                    for name in CONFIG_FILES.into_iter().chain(["setup.py"]) {
                        for read in [
                            addopts_plugins,
                            entry_point_plugins,
                            pythonpath,
                            package_roots,
                        ] {
                            let got = read(name, &text);
                            prop_assert!(got.len() <= MAX_PLUGINS);
                            any |= !got.is_empty();
                        }
                    }
                }
                found.add("damaged files with a plugin", any);
                Ok(())
            })
            .unwrap();
        found.check(1);
    }
}
