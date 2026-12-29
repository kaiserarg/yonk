//! Strict, line-oriented subset of TOML for CI pipelines.
use std::path::{Path, PathBuf};

pub const CONFIG_PATH: &str = ".yonk/ci.toml";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub main: String,
    pub remote: Option<String>,
    pub steps: Vec<StepConfig>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepConfig {
    pub kind: StepKind,
    pub name: String,
    pub required: bool,
    pub command: Option<String>,
    /// `check` steps only: fail on any finding, both-edited ones included.
    pub strict: bool,
    pub line: usize,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StepKind {
    Claim,
    Env,
    Check,
    Verify,
    Policy,
    Queue,
    Run,
}
impl StepKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Claim => "claim",
            Self::Env => "env",
            Self::Check => "check",
            Self::Verify => "verify",
            Self::Policy => "policy",
            Self::Queue => "queue",
            Self::Run => "run",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        [
            Self::Claim,
            Self::Env,
            Self::Check,
            Self::Verify,
            Self::Policy,
            Self::Queue,
            Self::Run,
        ]
        .into_iter()
        .find(|k| k.as_str() == s)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("cannot read {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("line {line}: {message}")]
    Invalid { line: usize, message: String },
}
fn invalid(line: usize, message: impl Into<String>) -> ConfigError {
    ConfigError::Invalid {
        line,
        message: message.into(),
    }
}
enum Value {
    Text(String),
    Bool(bool),
}
fn trim(s: &str) -> &str {
    s.trim_start_matches([' ', '\t'])
}
fn end(s: &str, line: usize) -> Result<(), ConfigError> {
    let s = trim(s);
    if s.is_empty() || s.starts_with('#') {
        Ok(())
    } else {
        Err(invalid(line, "unexpected trailing text"))
    }
}
fn value(s: &str, line: usize) -> Result<Value, ConfigError> {
    for (word, b) in [("true", true), ("false", false)] {
        if let Some(rest) = s.strip_prefix(word) {
            end(rest, line)?;
            return Ok(Value::Bool(b));
        }
    }
    let mut chars = s.chars();
    let Some(quote @ ('"' | '\'')) = chars.next() else {
        return Err(invalid(line, "unsupported value"));
    };
    let mut out = String::new();
    while let Some(c) = chars.next() {
        if c == quote {
            end(chars.as_str(), line)?;
            return Ok(Value::Text(out));
        }
        if quote == '"' && c == '\\' {
            out.push(match chars.next() {
                Some('n') => '\n',
                Some('t') => '\t',
                Some(c @ ('"' | '\\')) => c,
                _ => return Err(invalid(line, "unsupported escape")),
            });
        } else {
            out.push(c)
        }
    }
    Err(invalid(line, "unterminated string"))
}

#[derive(Default)]
struct Table<'a> {
    header: usize,
    fields: std::collections::BTreeMap<&'a str, (usize, Value)>,
}
impl Table<'_> {
    fn string(&self, key: &str) -> Result<Option<String>, ConfigError> {
        match self.fields.get(key) {
            None => Ok(None),
            Some((line, Value::Bool(_))) => Err(invalid(*line, format!("{key} must be a string"))),
            Some((line, Value::Text(s))) => {
                if s.trim().is_empty() {
                    return Err(invalid(*line, format!("blank {key}")));
                }
                if matches!(key, "main" | "remote") && s.starts_with('-') {
                    return Err(invalid(*line, format!("{key} cannot start with -")));
                }
                Ok(Some(s.clone()))
            }
        }
    }
    fn line(&self, key: &str) -> usize {
        self.fields.get(key).map_or(self.header, |f| f.0)
    }
    fn step(self) -> Result<StepConfig, ConfigError> {
        let kind = self
            .string("kind")?
            .ok_or_else(|| invalid(self.header, "missing kind"))?;
        let kind = StepKind::parse(&kind)
            .ok_or_else(|| invalid(self.line("kind"), format!("unknown kind {kind}")))?;
        let command = self.string("command")?;
        match (kind, &command) {
            (StepKind::Run, None) => return Err(invalid(self.header, "missing command")),
            (StepKind::Run, _) | (_, None) => (),
            _ => {
                return Err(invalid(
                    self.line("command"),
                    "command only allowed for run",
                ))
            }
        }
        let strict = match self.fields.get("strict") {
            None => false,
            Some((line, _)) if kind != StepKind::Check => {
                return Err(invalid(*line, "strict only allowed for check"))
            }
            Some((_, Value::Bool(b))) => *b,
            Some((line, _)) => return Err(invalid(*line, "strict must be a boolean")),
        };
        let required = match self.fields.get("required") {
            None => true,
            Some((_, Value::Bool(b))) => *b,
            Some((line, _)) => return Err(invalid(*line, "required must be a boolean")),
        };
        Ok(StepConfig {
            kind,
            name: self.string("name")?.unwrap_or_else(|| kind.as_str().into()),
            required,
            command,
            strict,
            line: self.header,
        })
    }
}

impl Config {
    pub fn load(repo_root: impl AsRef<Path>) -> Result<Self, ConfigError> {
        let path = repo_root.as_ref().join(CONFIG_PATH);
        let text =
            std::fs::read_to_string(&path).map_err(|source| ConfigError::Io { path, source })?;
        Self::parse(&text)
    }
    pub fn parse(text: &str) -> Result<Self, ConfigError> {
        let mut root = Table::default();
        let mut steps = Vec::new();
        for (i, s) in text
            .strip_prefix('\u{feff}')
            .unwrap_or(text)
            .lines()
            .enumerate()
        {
            let line = i + 1;
            // A bare CR can conceal an entire gate inside a comment.
            if s.chars().any(|c| c.is_control() && c != '\t') {
                return Err(invalid(line, "control character"));
            }
            let s = trim(s);
            if s.is_empty() || s.starts_with('#') {
                continue;
            }
            if let Some(rest) = s.strip_prefix("[[step]]") {
                end(rest, line)?;
                steps.push(Table {
                    header: line,
                    ..Default::default()
                });
                continue;
            }
            if s.starts_with('[') {
                return Err(invalid(line, "unsupported table"));
            }
            let (key, rhs) = s
                .split_once('=')
                .ok_or_else(|| invalid(line, "expected key = value"))?;
            let key = key.trim_end_matches([' ', '\t']);
            let known = if steps.is_empty() {
                matches!(key, "main" | "remote")
            } else {
                matches!(key, "name" | "kind" | "command" | "required" | "strict")
            };
            if !known {
                return Err(invalid(line, format!("unknown key {key}")));
            }
            let table = steps.last_mut().unwrap_or(&mut root);
            if table
                .fields
                .insert(key, (line, value(trim(rhs), line)?))
                .is_some()
            {
                return Err(invalid(line, format!("duplicate key {key}")));
            }
        }
        let main = root
            .string("main")?
            .ok_or_else(|| invalid(1, "missing main"))?;
        let remote = root.string("remote")?;
        if steps.is_empty() {
            return Err(invalid(1, "no steps"));
        }
        Ok(Self {
            main,
            remote,
            steps: steps
                .into_iter()
                .map(Table::step)
                .collect::<Result<_, _>>()?,
        })
    }
}
