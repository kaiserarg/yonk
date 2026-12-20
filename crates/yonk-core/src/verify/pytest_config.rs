//! `-p` plugins in pytest config and autoloaded `pytest11` entry points.
//!
//! pytest loads every `-p X` of `addopts` before collection, like a
//! `pytest_plugins` entry in the root `conftest.py`. This reads the specs
//! and packaging declarations textually. Missing a plugin can select fewer
//! tests, while matching an extra declaration can widen selection.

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
    let value = match file_name {
        "pytest.ini" | ".pytest.ini" | "tox.ini" => {
            ini_value(text, "[pytest]", "addopts").join(" ")
        }
        "setup.cfg" => ini_value(text, "[tool:pytest]", "addopts").join(" "),
        "pyproject.toml" => toml_addopts(text),
        _ => String::new(),
    };
    specs(&value)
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
            let mut section = "";
            for line in text.lines().map(str::trim) {
                if is_comment(line) {
                    continue;
                }
                if line.starts_with('[') {
                    section = line
                        .trim_start_matches('[')
                        .split('#')
                        .next()
                        .unwrap_or_default()
                        .trim()
                        .strip_suffix(']')
                        .unwrap_or_default();
                    continue;
                }
                let Some((key, value)) = line.split_once('=') else {
                    continue;
                };
                let value = value.trim_start();
                if section == "project.entry-points"
                    && key.trim().trim_matches(['"', '\'']) == "pytest11"
                    && value.starts_with('{')
                {
                    for lit in literals(&value.chars().collect::<Vec<_>>(), true) {
                        add(&lit);
                    }
                } else if let Some((prefix, group)) = section.rsplit_once('.') {
                    if matches!(
                        prefix,
                        "project.entry-points" | "tool.poetry.plugins" | "tool.flit.entrypoints"
                    ) && group.trim_matches(['"', '\'']) == "pytest11"
                    {
                        for lit in literals(&value.chars().collect::<Vec<_>>(), false) {
                            add(&lit);
                        }
                    }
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
            in_section = trimmed == section;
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

/// The `addopts` value of `[tool.pytest.ini_options]` or `[tool.pytest]`:
/// every string literal of a string or array value, joined by spaces.
fn toml_addopts(text: &str) -> String {
    let mut in_section = false;
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            let header = trimmed.split('#').next().unwrap_or("").trim();
            in_section = header == "[tool.pytest.ini_options]" || header == "[tool.pytest]";
            continue;
        }
        if !in_section {
            continue;
        }
        let Some((key, rest)) = trimmed.split_once('=') else {
            continue;
        };
        if key.trim() != "addopts" {
            continue;
        }
        // The value starts here and may run over the following lines.
        let mut src: Vec<char> = rest.trim_start().chars().collect();
        for more in lines.by_ref().take(10_000) {
            src.push('\n');
            src.extend(more.chars());
        }
        return literals(&src, false).join(" ");
    }
    String::new()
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
                        lit.push(n);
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
            out.push(lit);
            i = j + quote_len;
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

fn specs(value: &str) -> Vec<String> {
    let words: Vec<&str> = value
        .split_whitespace()
        .map(|w| w.trim_matches(['"', '\'']))
        .collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < words.len() && out.len() < MAX_PLUGINS {
        let w = words[i];
        i += 1;
        let spec = if w == "-p" {
            let next = words.get(i).copied();
            i += 1;
            next
        } else {
            w.strip_prefix("-p").filter(|_| !w.starts_with("--"))
        };
        if let Some(spec) = spec {
            if !spec.starts_with("no:") && is_dotted(spec) {
                out.push(spec.to_string());
            }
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
