use crate::parse::{self, LanguagePack};
use crate::{Entity, EntityKind};
use std::fmt;
use std::path::Path;

/// A language Yonk understands at the entity level: a handle to a registered
/// language pack (`crate::parse`, `docs/LANGUAGE_PACKS.md`). Everything else
/// falls back to line-level merging.
///
/// The built-in languages have constants (`Language::Go`); any registered
/// pack, built-in or not, is found by [`Language::from_path`] or
/// [`Language::from_name`].
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Language {
    /// The pack's [`LanguagePack::name`], unique across packs.
    name: &'static str,
}

// The constants keep the names the enum variants had.
#[allow(non_upper_case_globals)]
impl Language {
    /// `.ts`, `.mts`, `.cts`: the TypeScript grammar.
    pub const TypeScript: Language = Language::builtin("typescript");
    /// `.tsx`: the TSX grammar (TypeScript plus JSX), chosen directly so a
    /// `.tsx` file never pays for a failed TypeScript parse first.
    pub const Tsx: Language = Language::builtin("tsx");
    pub const JavaScript: Language = Language::builtin("javascript");
    pub const Python: Language = Language::builtin("python");
    pub const Go: Language = Language::builtin("go");
}

impl Language {
    const fn builtin(name: &'static str) -> Self {
        Self { name }
    }

    /// Detect a supported language from a file path: first by its file
    /// name (`BUILD`, `Dockerfile`, `Dockerfile.*`: a pack's `filenames()`),
    /// then by its extension, case-insensitively.
    pub fn from_path(path: &Path) -> Option<Self> {
        let file_name = path.file_name()?.to_str()?;
        if let Some(pack) = parse::pack_for_file_name(file_name) {
            return Some(Self::of(pack));
        }
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        parse::packs()
            .find(|p| p.extensions().contains(&ext.as_str()))
            .map(Self::of)
    }

    /// The registered language with this [`name`](Self::name).
    pub fn from_name(name: &str) -> Option<Self> {
        parse::packs().find(|p| p.name() == name).map(Self::of)
    }

    /// Every registered language, in registration order.
    pub fn all() -> impl Iterator<Item = Self> {
        parse::packs().map(Self::of)
    }

    /// The pack's lower-case file extensions, without the dot (`["go"]`).
    /// `yonk setup` routes each one to the merge driver.
    pub fn extensions(self) -> &'static [&'static str] {
        self.pack().map_or(&[], |p| p.extensions())
    }

    /// File names (no directory) the pack is detected by (`["BUILD"]`),
    /// each exact or a one-`*` glob (`Dockerfile.*`); usually empty.
    /// `yonk setup` routes each one to the merge driver.
    pub fn filenames(self) -> &'static [&'static str] {
        self.pack().map_or(&[], |p| p.filenames())
    }

    /// Stable lower-case name (`"typescript"`), as in the stats file.
    pub fn name(self) -> &'static str {
        self.name
    }

    fn of(pack: &'static dyn LanguagePack) -> Self {
        Self { name: pack.name() }
    }

    /// The pack behind this language; `None` only for a constant whose pack
    /// is not registered.
    pub(crate) fn pack(self) -> Option<&'static dyn LanguagePack> {
        parse::pack(self)
    }

    /// Whether methods nest inside a class entity (see
    /// [`LanguagePack::nests_members`]).
    pub(crate) fn nests_members(self) -> bool {
        self.pack().map_or(true, |p| p.nests_members())
    }

    /// Whether members of members keep their order (see
    /// [`LanguagePack::orders_deep_members`]).
    pub(crate) fn orders_deep_members(self) -> bool {
        self.pack().map_or(true, |p| p.orders_deep_members())
    }

    /// Whether a scope may define `name` more than once (see
    /// [`LanguagePack::may_repeat`]).
    pub(crate) fn may_repeat(self, name: &str) -> bool {
        self.pack().is_some_and(|p| p.may_repeat(name))
    }

    /// Whether an entity changed the container it sits in between any two
    /// of `versions` (see [`LanguagePack::container_changed`]).
    pub(crate) fn container_changed(self, versions: &[&[Entity]]) -> bool {
        self.pack().is_some_and(|p| p.container_changed(versions))
    }

    /// Whether the merged text holds code twice, or lost it, that a side
    /// carried between entities (see [`LanguagePack::carried_wrongly`]).
    pub(crate) fn carried_wrongly(self, versions: [(&[Entity], &str); 4]) -> bool {
        self.pack().is_some_and(|p| p.carried_wrongly(versions))
    }

    /// Whether a container takes another form in one input than in
    /// another (see [`LanguagePack::form_changed`]).
    pub(crate) fn form_changed(self, versions: &[&[Entity]]) -> bool {
        self.pack().is_some_and(|p| p.form_changed(versions))
    }

    /// Added units the merge must conflict, per side (see
    /// [`LanguagePack::rival_adds`]).
    pub(crate) fn rival_adds(self, versions: &[&[Entity]]) -> Option<[Vec<String>; 2]> {
        self.pack()
            .map_or(Some([Vec::new(), Vec::new()]), |p| p.rival_adds(versions))
    }

    /// Display only: a finer label for an entity of `kind` with source
    /// `text` (`interface` or `enum` for a TypeScript type the parser keys
    /// as a [`EntityKind::Class`]), or `None` to keep the kind's own label
    /// (see `LanguagePack::container_label`). The merge never uses it.
    pub fn container_label(self, kind: EntityKind, text: &str) -> Option<&'static str> {
        self.pack().and_then(|p| p.container_label(kind, text))
    }

    /// Display only: a finer label for a member with source `text` nested
    /// in a container labelled `container` (`field`, `method` or `member` for
    /// a TypeScript interface or enum member), or `None` to keep the member
    /// kind's own label (see `LanguagePack::member_label`). The merge never
    /// uses it.
    pub fn member_label(self, container: &str, text: &str) -> Option<&'static str> {
        self.pack().and_then(|p| p.member_label(container, text))
    }

    /// Display only: the name to print for an entity keyed `name` and
    /// labelled `label` (`describe('.send(body)')` for a test suite keyed
    /// `describe('%2Esend(body)')`), or `None` to print the key (see
    /// `LanguagePack::display_name`). The merge never uses it.
    pub fn display_name(self, label: &str, name: &str) -> Option<String> {
        self.pack().and_then(|p| p.display_name(label, name))
    }
}

impl fmt::Debug for Language {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name)
    }
}

impl fmt::Display for Language {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_supported_languages() {
        let cases: &[(&str, Option<Language>)] = &[
            ("a/b.tsx", Some(Language::Tsx)),
            ("App.TSX", Some(Language::Tsx)),
            ("a/b.ts", Some(Language::TypeScript)),
            ("m.mts", Some(Language::TypeScript)),
            ("c.cts", Some(Language::TypeScript)),
            ("x.js", Some(Language::JavaScript)),
            ("x.jsx", Some(Language::JavaScript)),
            ("x.mjs", Some(Language::JavaScript)),
            ("x.cjs", Some(Language::JavaScript)),
            ("x.PY", Some(Language::Python)),
            ("x.pyi", Some(Language::Python)),
            ("main.go", Some(Language::Go)),
            ("README.md", None),
            ("Makefile", None),
        ];
        for (path, want) in cases {
            assert_eq!(Language::from_path(Path::new(path)), *want, "{path}");
        }
    }

    #[test]
    fn extensions_round_trip_through_from_path() {
        assert_eq!(Language::Go.extensions(), &["go"]);
        for lang in Language::all() {
            assert!(!lang.extensions().is_empty(), "{lang}");
            for ext in lang.extensions() {
                let path = format!("f.{ext}");
                assert_eq!(Language::from_path(Path::new(&path)), Some(lang));
            }
        }
    }

    #[test]
    fn filenames_round_trip_through_from_path() {
        assert!(Language::Go.filenames().is_empty());
        let toy = Language::from_name("toy").expect("test pack registered");
        assert!(
            toy.filenames().contains(&"TOYBUILD"),
            "{:?}",
            toy.filenames()
        );
        for lang in Language::all() {
            for name in lang.filenames() {
                for path in [name.to_string(), format!("a/b/{name}")] {
                    assert_eq!(Language::from_path(Path::new(&path)), Some(lang), "{path}");
                }
            }
        }
    }
}
