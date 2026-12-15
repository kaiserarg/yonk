//! Resolve `<path>::<name>` to the byte span of one entity, for the
//! commands that write code by entity (`yonk edit`, `yonk refactor`).
//!
//! The span is exactly what `yonk show` prints: the entity's whole lines,
//! leading doc comments, decorators and attributes included, so an agent can
//! `yonk show` a function, change it and hand it back to `yonk edit
//! replace`. Lookup is `yonk show`'s: the full name (`Counter.inc`) first,
//! then its last part (`inc`) when that is unique.

use std::ops::Range;
use std::path::Path;

use yonk_core::Language;

use crate::outline::{self, Item, Outline};
use crate::show::{self, Lookup};

/// One resolved entity.
#[derive(Debug, Clone)]
pub(crate) struct Resolved {
    pub lang: Language,
    /// What `yonk edit` prints as its kind: `outline`'s label (`fn`, or
    /// `interface` or `enum` for a TypeScript type the merge keys as a
    /// class). Display only.
    pub label: &'static str,
    /// Full name, as the merge engine and claims key it (`Counter.inc`).
    pub name: String,
    /// The identifier its definition spells (`inc`).
    pub ident: String,
    /// Byte range of its lines, final newline included.
    pub range: Range<usize>,
    /// 1-based first and last line.
    pub start: usize,
    pub end: usize,
}

/// Why a name did not resolve. The `Display` text is ready for an agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ResolveError {
    Unsupported(String),
    Unparsed(String),
    Missing {
        name: String,
        closest: Vec<String>,
    },
    Ambiguous {
        name: String,
        candidates: Vec<String>,
    },
}

impl std::fmt::Display for ResolveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ResolveError::Unsupported(path) => {
                write!(f, "{path}: unsupported language, no entities to edit")
            }
            ResolveError::Unparsed(msg) => write!(f, "{msg}"),
            ResolveError::Missing { name, closest } if closest.is_empty() => {
                write!(f, "no entity `{name}`")
            }
            ResolveError::Missing { name, closest } => {
                write!(f, "no entity `{name}`; closest: {}", closest.join(", "))
            }
            ResolveError::Ambiguous { name, candidates } => {
                write!(
                    f,
                    "`{name}` is ambiguous; use one of: {}",
                    candidates.join(", ")
                )
            }
        }
    }
}

impl std::error::Error for ResolveError {}

/// Split `<path>::<name>`; `None` when either half is empty.
pub(crate) fn split_target(target: &str) -> Option<(&str, &str)> {
    target
        .split_once("::")
        .filter(|(p, n)| !p.is_empty() && !n.is_empty())
}

/// Resolve `name` in `src`, the contents of `path` (whose extension picks
/// the language). Parses once.
pub(crate) fn resolve(path: &str, src: &str, name: &str) -> Result<Resolved, ResolveError> {
    let Some(lang) = Language::from_path(Path::new(path)) else {
        return Err(ResolveError::Unsupported(path.to_string()));
    };
    let items = match outline::outline(Some(lang), src) {
        Outline::Entities { items, .. } => items,
        Outline::Unparsed { error, .. } => {
            return Err(ResolveError::Unparsed(format!(
                "{path}: {error}; fix it before editing by entity"
            )))
        }
        Outline::Unsupported { .. } => return Err(ResolveError::Unsupported(path.to_string())),
    };
    let all = show::flat(&items);
    match show::lookup(&all, name) {
        Lookup::Found(item) => Ok(resolved(lang, item)),
        Lookup::Ambiguous(c) => Err(ResolveError::Ambiguous {
            name: name.to_string(),
            candidates: c.iter().map(|i| format!("{path}::{}", i.name)).collect(),
        }),
        Lookup::Missing => Err(ResolveError::Missing {
            name: name.to_string(),
            closest: show::closest(&all, name, 5),
        }),
    }
}

fn resolved(lang: Language, item: &Item) -> Resolved {
    Resolved {
        lang,
        label: item.label,
        name: item.name.clone(),
        ident: show::last_part(&item.name).to_string(),
        range: item.bytes.clone(),
        start: item.start,
        end: item.end,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_members_and_reports_misses() {
        let src = "class Counter {\n  inc() {\n    return 1;\n  }\n}\n\nfunction add(a: number) {\n  return a;\n}\n";
        let r = resolve("a.ts", src, "inc").unwrap();
        assert_eq!(r.name, "Counter.inc");
        assert_eq!(r.ident, "inc");
        assert_eq!(&src[r.range.clone()], "  inc() {\n    return 1;\n  }\n");
        assert_eq!((r.start, r.end), (2, 4));
        let r = resolve("a.ts", src, "add").unwrap();
        assert_eq!(r.label, "fn");
        assert!(matches!(
            resolve("a.ts", src, "ad"),
            Err(ResolveError::Missing { closest, .. }) if closest.contains(&"add".to_string())
        ));
        assert!(matches!(
            resolve("a.txt", src, "add"),
            Err(ResolveError::Unsupported(_))
        ));
        assert!(matches!(
            resolve("a.py", "def f(:\n", "f"),
            Err(ResolveError::Unparsed(_))
        ));
    }

    #[test]
    fn split_target_needs_both_halves() {
        assert_eq!(split_target("a.ts::f"), Some(("a.ts", "f")));
        assert_eq!(split_target("a.ts::"), None);
        assert_eq!(split_target("a.ts"), None);
    }
}
