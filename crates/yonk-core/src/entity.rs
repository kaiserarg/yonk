use std::ops::Range;

/// The kind of a top-level code entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EntityKind {
    Function,
    Class,
    Method,
    Type,
    Constant,
    Import,
    /// A top-level statement with a stable key, merged as its own unit: an
    /// assignment keyed by its target (`exports.version`, `app.config["x"]`)
    /// or a call keyed by its callee and first string argument
    /// (`describe('router')`). Statements without such a key, and keys that
    /// repeat in one file, stay interstitial.
    Statement,
    /// Anything between entities (comments, blank lines, statements).
    Interstitial,
}

/// A named span of source code that Yonk merges as a unit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entity {
    pub kind: EntityKind,
    /// Identity used to match the entity across base / ours / theirs.
    pub name: String,
    /// Byte range in the source file.
    pub span: Range<usize>,
}

impl Entity {
    /// The key used to match entities across versions.
    pub fn key(&self) -> (EntityKind, &str) {
        (self.kind, self.name.as_str())
    }
}
