//! Go language pack.

use super::{field_text, leading_start, named_children, text, Item, LanguagePack};
use crate::{Entity, EntityKind};
use std::collections::HashMap;
use tree_sitter::Node;

pub(super) const PACKS: &[&dyn LanguagePack] = &[&Go];

/// `.go`.
struct Go;

impl LanguagePack for Go {
    fn name(&self) -> &'static str {
        "go"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["go"]
    }
    fn grammar(&self) -> tree_sitter::Language {
        tree_sitter_go::LANGUAGE.into()
    }
    fn needs_final_newline(&self) -> bool {
        true
    }
    fn collect(&self, root: Node, src: &str, items: &mut Vec<Item>) {
        collect(root, src, items);
    }
    /// Methods sit at top level as `Recv.method`, outside the type.
    fn nests_members(&self) -> bool {
        false
    }
    /// `init` and the blank identifier `_` (as in `var _ I = (*T)(nil)`)
    /// may be defined many times in one package.
    fn may_repeat(&self, name: &str) -> bool {
        matches!(name, "init" | "_")
    }
    /// A spec that moved to another group, or in or out of one (see
    /// [`group_changed`]).
    /// Or a struct field or interface method that landed in another type,
    /// or out of the order both sides gave it (see [`members_changed`]).
    fn container_changed(&self, versions: &[&[Entity]]) -> bool {
        group_changed(versions) || members_changed(versions)
    }
}

/// Collect the top-level entities of a `source_file` node.
fn collect(root: Node, src: &str, items: &mut Vec<Item>) {
    let children = named_children(root);
    for (i, node) in children.iter().enumerate() {
        let start = leading_start(&children, i, src);
        let end = node.end_byte();
        let mut push = |kind, name: &str| {
            items.push(Item {
                kind,
                name: name.to_string(),
                start,
                end,
            })
        };
        match node.kind() {
            "import_declaration" => push(EntityKind::Import, "import"),
            "function_declaration" => {
                if let Some(name) = field_text(*node, "name", src) {
                    push(EntityKind::Function, name);
                }
            }
            "method_declaration" => {
                let Some(name) = field_text(*node, "name", src) else {
                    continue;
                };
                match receiver_type(*node, src) {
                    Some(recv) => push(EntityKind::Method, &format!("{recv}.{name}")),
                    None => push(EntityKind::Method, name),
                }
            }
            "type_declaration" | "const_declaration" | "var_declaration" => {
                if let Some(group) = Group::of(*node, src) {
                    group.push(items, start, src);
                    continue;
                }
                if let Some(body) = Body::of(*node, src) {
                    body.push(items, start, src);
                    continue;
                }
                // `type T ...` / `const A = 1`, or a group kept whole (one
                // that uses `iota` or implicit repetition, or does not put
                // each spec on its own line), named by its first spec.
                let (kind, name) = if node.kind() == "type_declaration" {
                    let name = named_children(*node)
                        .into_iter()
                        .find_map(|spec| field_text(spec, "name", src));
                    (EntityKind::Type, name)
                } else {
                    (EntityKind::Constant, first_spec_name(*node, src))
                };
                if let Some(name) = name {
                    items.push(Item {
                        kind,
                        name: name.to_string(),
                        start,
                        end,
                    });
                }
            }
            _ => {}
        }
    }
}

/// The receiver's base type name: `func (s *Server[T]) M()` -> `Server`.
fn receiver_type(method: Node, src: &str) -> Option<String> {
    let params = method.child_by_field_name("receiver")?;
    let param = named_children(params)
        .into_iter()
        .find(|p| p.kind() == "parameter_declaration")?;
    let mut ty = param.child_by_field_name("type")?;
    loop {
        ty = match ty.kind() {
            "pointer_type" | "parenthesized_type" => ty.named_child(0)?,
            "generic_type" => ty.child_by_field_name("type")?,
            _ => return Some(text(ty, src).to_string()),
        };
    }
}

/// The first declared name in a `const`/`var` declaration (possibly grouped).
fn first_spec_name<'a>(decl: Node, src: &'a str) -> Option<&'a str> {
    for child in named_children(decl) {
        match child.kind() {
            "const_spec" | "var_spec" => return field_text(child, "name", src),
            "var_spec_list" => return first_spec_name(child, src),
            _ => {}
        }
    }
    None
}

/// A parenthesized `const ( ... )`, `var ( ... )` or `type ( ... )` group
/// that is split into one entity per spec, so two agents adding or editing
/// different specs of one group don't conflict. Like a class (see
/// `push_class`), the group yields an opening entity (`const (`: the
/// keyword, the parenthesis and any doc comment above), one entity per spec
/// named after the spec's first name, and a closing entity (`const )`: the
/// closing parenthesis). The closing parenthesis is a named entity, not an
/// interstitial, so a spec added by one side is never placed inside another
/// group when the other side deleted its own group: walking back from it
/// meets that group's closer first, which lands it at top level, where it
/// fails to parse and the merge falls back to lines. Repeated groups get
/// `#n` keys (`const (#2`), so the merge falls back to lines when groups
/// are added, deleted or moved.
struct Group<'t> {
    keyword: &'static str,
    kind: EntityKind,
    /// The node whose children are the specs, `(` and `)`.
    list: Node<'t>,
    close: Node<'t>,
}

impl<'t> Group<'t> {
    /// The group `decl` forms, if it should be split. Groups whose
    /// meaning depends on the order of their specs stay whole: a `const`
    /// group that uses `iota` or leaves out a value (implicit repetition of
    /// the previous spec's expression). So do groups that don't put each
    /// spec and the closing parenthesis on a line of their own, whose specs
    /// don't fit whole lines.
    fn of(decl: Node<'t>, src: &str) -> Option<Self> {
        let (keyword, kind) = match decl.kind() {
            "const_declaration" => ("const", EntityKind::Constant),
            "var_declaration" => ("var", EntityKind::Constant),
            "type_declaration" => ("type", EntityKind::Type),
            _ => return None,
        };
        let list = if keyword == "var" {
            named_children(decl)
                .into_iter()
                .find(|c| c.kind() == "var_spec_list")?
        } else {
            decl
        };
        let mut cursor = list.walk();
        let children: Vec<Node> = list.children(&mut cursor).collect();
        let open = children.iter().find(|c| c.kind() == "(")?;
        let close = *children.iter().rev().find(|c| c.kind() == ")")?;
        let bytes = src.as_bytes();
        let mut specs = 0;
        for child in &children {
            if !child.is_named() || child.kind() == "comment" {
                continue;
            }
            if !is_spec(child.kind()) || spec_name(*child, src).is_none() {
                return None;
            }
            if !starts_line(bytes, child.start_byte()) || child.start_byte() < open.end_byte() {
                return None;
            }
            if keyword == "const" && order_sensitive(*child, src) {
                return None;
            }
            specs += 1;
        }
        if specs == 0 || !starts_line(bytes, close.start_byte()) {
            return None;
        }
        Some(Group {
            keyword,
            kind,
            list,
            close,
        })
    }

    /// Push the opener, one item per spec and the closer. `start` is where
    /// the declaration's entity starts (its doc comment, if any).
    fn push(&self, items: &mut Vec<Item>, start: usize, src: &str) {
        let bytes = src.as_bytes();
        let members = named_children(self.list);
        let opener_at = items.len();
        items.push(Item {
            kind: self.kind,
            name: format!("{} (", self.keyword),
            start,
            end: start,
        });
        let mut first = None;
        for (i, member) in members.iter().enumerate() {
            if !is_spec(member.kind()) {
                continue;
            }
            let Some(name) = spec_name(*member, src) else {
                continue;
            };
            let m_start = line_start(bytes, leading_start(&members, i, src));
            first.get_or_insert(m_start);
            // A struct or interface spec splits into its members too.
            if let Some(body) = (member.kind() == "type_spec")
                .then(|| Body::of_spec(*member, src))
                .flatten()
            {
                body.push(items, m_start, src);
                continue;
            }
            items.push(Item {
                kind: self.kind,
                name: name.to_string(),
                start: m_start,
                end: member.end_byte(),
            });
        }
        let close_start = line_start(bytes, self.close.start_byte());
        items[opener_at].end = first.unwrap_or(close_start);
        items.push(Item {
            kind: self.kind,
            name: format!("{} )", self.keyword),
            start: close_start,
            end: self.close.end_byte(),
        });
    }
}

/// Suffix of a split type's closing-brace entity: `Config }`.
const CLOSER: &str = " }";

/// A `type X struct { ... }` or `type X interface { ... }` declaration
/// that is split into member entities, so two agents adding or editing
/// different fields (or interface methods) of one type don't conflict.
/// Like a `const ( ... )` [`Group`], it yields an opening entity `X` (the
/// doc comment and the `type X struct {` line), one entity per member named
/// `X.member`, and a closing entity `X }` (the closing brace). All are of
/// kind `Type`, so a field never shares a key with a same-named method
/// (`func (x X) Name()` is the `Method` `X.Name`). The closer is a named
/// entity, not an interstitial, so a member added at the end on both sides
/// goes before it, ours then theirs, and a member added to a type the other
/// side deleted lands at top level, where it fails to parse and the merge
/// falls back to lines.
///
/// A member is a field (named by its first name: `X, Y int` is `X`), an
/// embedded field (named by its type, `*pkg.Logger` is `Logger`, as Go
/// names it), an interface method or an embedded interface (named with its
/// package, `io.Reader`: see [`embedded_interface_key`]). Its doc
/// comment, struct tag and a comment trailing it on its last line are part
/// of it. A struct or interface spec inside a `type ( ... )` [`Group`] is
/// split the same way, between the group's opener and closer.
struct Body<'t> {
    name: &'t str,
    /// Each member's entity name and byte range.
    members: Vec<(String, usize, usize)>,
    close: Node<'t>,
}

impl<'t> Body<'t> {
    /// The body `decl` declares, if it should be split: a lone (not
    /// parenthesized) `type_spec` that [`Body::of_spec`] splits. Specs in
    /// a `type ( ... )` group are split by [`Group::push`].
    fn of(decl: Node<'t>, src: &'t str) -> Option<Self> {
        let mut specs = named_children(decl)
            .into_iter()
            .filter(|c| c.kind() != "comment");
        let spec = specs.next()?;
        if spec.kind() != "type_spec" || specs.next().is_some() {
            return None;
        }
        Self::of_spec(spec, src)
    }

    /// The body of `spec`, if it should be split: a `type_spec` of a
    /// struct or interface type whose members and closing brace each start
    /// a line of their own, whose members own their lines, and whose member
    /// names are distinct. A type kept whole (a one-line `struct{}`, fields
    /// sharing a line, a constraint union `~int | ~string`) stays one
    /// entity.
    fn of_spec(spec: Node<'t>, src: &'t str) -> Option<Self> {
        let name = spec_name(spec, src)?;
        let ty = spec.child_by_field_name("type")?;
        let list = match ty.kind() {
            "struct_type" => named_children(ty)
                .into_iter()
                .find(|c| c.kind() == "field_declaration_list")?,
            "interface_type" => ty,
            _ => return None,
        };
        let mut cursor = list.walk();
        let children: Vec<Node> = list.children(&mut cursor).collect();
        let open = *children.iter().find(|c| c.kind() == "{")?;
        let close = *children.iter().rev().find(|c| c.kind() == "}")?;
        let bytes = src.as_bytes();
        if !starts_line(bytes, close.start_byte()) {
            return None;
        }
        let named: Vec<Node> = children.into_iter().filter(|c| c.is_named()).collect();
        let mut members = Vec::with_capacity(named.len());
        let mut seen = std::collections::HashSet::with_capacity(named.len());
        for (i, member) in named.iter().enumerate() {
            if member.kind() == "comment" {
                continue;
            }
            if member.start_byte() < open.end_byte() || !starts_line(bytes, member.start_byte()) {
                return None;
            }
            let (key, names) = member_names(*member, src)?;
            if !names.into_iter().all(|n| seen.insert(n)) {
                return None;
            }
            // A comment on the member's last line is its own.
            let mut end = member.end_byte();
            if let Some(next) = named.get(i + 1).filter(|n| n.kind() == "comment") {
                if !bytes.get(end..next.start_byte())?.contains(&b'\n') {
                    end = next.end_byte();
                }
            }
            let owns_end = bytes
                .get(end..)?
                .iter()
                .take_while(|&&b| b != b'\n')
                .all(u8::is_ascii_whitespace);
            if !owns_end || end > close.start_byte() {
                return None;
            }
            let start = line_start(bytes, leading_start(&named, i, src));
            members.push((format!("{name}.{key}"), start, end));
        }
        Some(Body {
            name,
            members,
            close,
        })
    }

    /// Push the opener, one item per member and the closer. `start` is
    /// where the declaration's entity starts (its doc comment, if any).
    fn push(&self, items: &mut Vec<Item>, start: usize, src: &str) {
        let close_start = line_start(src.as_bytes(), self.close.start_byte());
        let header_end = self.members.first().map_or(close_start, |m| m.1);
        items.push(Item {
            kind: EntityKind::Type,
            name: self.name.to_string(),
            start,
            end: header_end.max(start),
        });
        for (name, m_start, m_end) in &self.members {
            items.push(Item {
                kind: EntityKind::Type,
                name: name.clone(),
                start: *m_start,
                end: *m_end,
            });
        }
        items.push(Item {
            kind: EntityKind::Type,
            name: format!("{}{CLOSER}", self.name),
            start: close_start,
            end: self.close.end_byte(),
        });
    }
}

/// A struct or interface member's key and every name it declares (`X, Y
/// int` declares `X` and `Y` and is keyed `X`). An embedded struct field is
/// keyed by its field name, an embedded interface by its qualified name.
/// `None` for a member that can't be keyed (a constraint union, `~int`),
/// which keeps its type whole.
fn member_names<'a>(member: Node, src: &'a str) -> Option<(&'a str, Vec<&'a str>)> {
    match member.kind() {
        "field_declaration" => {
            let mut cursor = member.walk();
            let names: Vec<&str> = member
                .children_by_field_name("name", &mut cursor)
                .map(|n| text(n, src))
                .collect();
            match names.first() {
                Some(&first) => Some((first, names)),
                // Embedded: `Logger`, `*Logger`, `pkg.Logger`, `List[T]`.
                None => {
                    let name = embedded_name(member.child_by_field_name("type")?, src)?;
                    Some((name, vec![name]))
                }
            }
        }
        "method_elem" | "method_spec" => {
            let name = field_text(member, "name", src)?;
            Some((name, vec![name]))
        }
        "type_elem" => {
            let types = named_children(member);
            let [ty] = types.as_slice() else {
                return None;
            };
            let name = embedded_interface_key(*ty, src)?;
            Some((name, vec![name]))
        }
        _ => None,
    }
}

/// The name Go gives an embedded type: its unqualified base name.
fn embedded_name<'a>(mut ty: Node, src: &'a str) -> Option<&'a str> {
    loop {
        ty = match ty.kind() {
            "type_identifier" => return Some(text(ty, src)),
            "qualified_type" => ty.child_by_field_name("name")?,
            "generic_type" => ty.child_by_field_name("type")?,
            "pointer_type" => ty.named_child(0)?,
            _ => return None,
        };
    }
}

/// The key of an interface embedded in another: its name with the package
/// (`a.Reader`) and without type arguments (`a.Set[int]` is `a.Set`). Unlike
/// an embedded struct field, it declares no name of its own, so `a.Reader`
/// and `b.Reader` can stand in one interface. `None` for a qualified name
/// that is not written in one piece, which keeps the type whole.
fn embedded_interface_key<'a>(ty: Node, src: &'a str) -> Option<&'a str> {
    match ty.kind() {
        "generic_type" => embedded_interface_key(ty.child_by_field_name("type")?, src),
        "qualified_type" => {
            let name = text(ty, src);
            (!name.contains(|c: char| c.is_whitespace() || c == '/')).then_some(name)
        }
        _ => embedded_name(ty, src),
    }
}

/// Whether both sides dropped an embedded interface of `base` and don't
/// agree on what replaces it: `a.Reader` became `b.Reader` on one side, and
/// `c.Reader` or nothing on the other. Keyed by qualified name (see
/// [`embedded_interface_key`]), that looks like one shared deletion and
/// unrelated additions, but both sides edited one line, so the merge falls
/// back to lines.
fn requalified_apart(base: &[Entity], ours: &[Entity], theirs: &[Entity]) -> bool {
    /// The members of each type, as `(type, member)`.
    fn members(v: &[Entity]) -> impl Iterator<Item = (&str, &str)> {
        v.iter()
            .filter(|e| e.kind == EntityKind::Type)
            .filter_map(|e| e.name.split_once('.'))
    }
    // Only an embedded interface has a package in its key.
    if ![base, ours, theirs]
        .iter()
        .any(|v| members(v).any(|(_, member)| member.contains('.')))
    {
        return false;
    }
    type Members<'a> = std::collections::HashSet<(&'a str, &'a str)>;
    let [before, ours, theirs] = [base, ours, theirs].map(|v| members(v).collect::<Members>());
    fn last(member: &str) -> &str {
        member.rsplit_once('.').map_or(member, |(_, name)| name)
    }
    before
        .iter()
        .filter(|k| !ours.contains(*k) && !theirs.contains(*k))
        .any(|&(owner, gone)| {
            let replaces = |k: &&(&str, &str)| {
                k.0 == owner && last(k.1) == last(gone) && !before.contains(*k)
            };
            let in_ours: Members = ours.iter().filter(replaces).copied().collect();
            let in_theirs: Members = theirs.iter().filter(replaces).copied().collect();
            in_ours != in_theirs
        })
}

/// Whether `side` moved a member of a type in `base` to another type: it
/// lacks `A.f` and has a new `B.f`, as when it renamed `A` to `B` or moved
/// fields from one struct into another. The matcher would pair the two as a
/// rename and carry the other side's edit of `A.f` over to `B.f`; like a
/// spec moved between `const` groups, the merge falls back to lines then.
fn moves_member(base: &[Entity], side: &[Entity]) -> bool {
    fn keys(v: &[Entity]) -> std::collections::HashSet<(&str, &str)> {
        v.iter()
            .filter(|e| e.kind == EntityKind::Type)
            .filter_map(|e| e.name.split_once('.'))
            .collect()
    }
    let (before, after) = (keys(base), keys(side));
    let gone: std::collections::HashSet<&str> = before
        .iter()
        .filter(|k| !after.contains(*k))
        .map(|&(_, field)| field)
        .collect();
    !gone.is_empty()
        && after
            .iter()
            .any(|k| !before.contains(k) && gone.contains(k.1))
}

/// Safety net for split struct and interface bodies (see [`Body`]), given
/// `versions` as base, ours, theirs and the merged result. True when
///
/// - a type is split into members in one version and kept whole in
///   another (reformatted to one line, say): the members can't be told
///   apart from the whole, so the merge falls back to lines;
/// - a member key is numbered (`X.A#2`: a duplicate);
/// - a side moved a member to another type (see [`moves_member`]);
/// - the sides replaced one embedded interface differently (see
///   [`requalified_apart`]);
/// - the result has a type or member neither side has, such as a field
///   one side added to a grouped struct the other side deleted, which
///   parses as a spec of the `type ( ... )` group, or a field one side
///   added that followed its neighbours into another type the other side
///   moved them to (`Old.A` merged as `New.A`);
/// - the result orders two members of a type differently from every side
///   that has both: struct field order is layout and positional literals'
///   meaning, so a merge keeps each side's order and never invents one.
///   An interface that embeds a package's interface (`A.io.Reader`) is
///   exempt: its order means nothing, and an embed both sides added in
///   different places, kept once, can only follow one of them.
fn members_changed(versions: &[&[Entity]]) -> bool {
    let is_member = |e: &Entity| {
        e.kind == EntityKind::Type && (e.name.contains('.') || e.name.ends_with(CLOSER))
    };
    if !versions.iter().any(|v| v.iter().any(is_member)) {
        return false;
    }
    let mut split: HashMap<&str, bool> = HashMap::new();
    for version in versions {
        let closers: std::collections::HashSet<&str> = version
            .iter()
            .filter(|e| e.kind == EntityKind::Type)
            .filter_map(|e| e.name.strip_suffix(CLOSER))
            .collect();
        for e in version.iter().filter(|e| e.kind == EntityKind::Type) {
            let name = e.name.as_str();
            if unnumbered(name) != name && !matches!(unnumbered(name), "type (" | "type )") {
                return true;
            }
            if name.contains(['.', ' ']) {
                continue;
            }
            let is_split = closers.contains(name);
            if *split.entry(name).or_insert(is_split) != is_split {
                return true;
            }
        }
    }
    let [base, ours, theirs, result] = versions else {
        return false;
    };
    if moves_member(base, ours)
        || moves_member(base, theirs)
        || requalified_apart(base, ours, theirs)
    {
        return true;
    }
    // A member that lost its type inside a `type ( ... )` group still
    // parses, as a spec of its own (`W int`): no side has that spec.
    fn types(v: &[Entity]) -> std::collections::HashSet<&str> {
        v.iter()
            .filter(|e| e.kind == EntityKind::Type)
            .map(|e| e.name.as_str())
            .collect()
    }
    let (ours_types, theirs_types) = (types(ours), types(theirs));
    if types(result)
        .iter()
        .any(|n| !ours_types.contains(n) && !theirs_types.contains(n))
    {
        return true;
    }
    let members = |v: &'_ [Entity]| -> HashMap<String, usize> {
        v.iter()
            .enumerate()
            .filter(|(_, e)| is_member(e))
            .map(|(i, e)| (e.name.clone(), i))
            .collect()
    };
    let (in_ours, in_theirs) = (members(ours), members(theirs));
    let merged: Vec<&str> = result
        .iter()
        .filter(|e| is_member(e) && e.name.contains('.'))
        .map(|e| e.name.as_str())
        .collect();
    if merged
        .iter()
        .any(|n| !in_ours.contains_key(*n) && !in_theirs.contains_key(*n))
    {
        return true;
    }
    let mut by_owner: HashMap<&str, Vec<&str>> = HashMap::new();
    for n in merged {
        if let Some((owner, _)) = n.split_once('.') {
            by_owner.entry(owner).or_default().push(n);
        }
    }
    // Only an embedded interface's key has a package: an embedded struct
    // field `io.Reader` is `A.Reader`.
    let is_qualified_embed = |n: &&str| {
        n.split_once('.')
            .is_some_and(|(_, member)| member.contains('.'))
    };
    for names in by_owner.values() {
        if names.iter().any(is_qualified_embed) {
            continue;
        }
        for (i, a) in names.iter().enumerate() {
            for b in &names[i + 1..] {
                // Per side that has both: whether it puts `a` before `b`.
                let order = |side: &HashMap<String, usize>| Some(side.get(*a)? < side.get(*b)?);
                match (order(&in_ours), order(&in_theirs)) {
                    (Some(false), Some(false) | None) | (None, Some(false)) => return true,
                    _ => {}
                }
            }
        }
    }
    false
}

/// Whether a `const`/`var`/`type` entity sits in a different group (or
/// at top level instead of in a group, or the other way round) in two of
/// `versions` that both have it. Groups are told apart by their opener's
/// key (`const (`, `var (#2`), so moving a spec, dissolving or deleting a
/// group, changing its keyword or adding a group before it all count.
///
/// The merge engine places one side's new or changed spec next to its
/// neighbours, but a flat language has no class to keep it in its group: if
/// the other side moved those neighbours into a `var` group, the spec would
/// follow them, and a `const` would silently become a `var`. Comparing the
/// merged result's groups with the inputs' catches that (the spec's group
/// differs from the side that wrote it), and comparing the inputs with each
/// other makes any group move fall back to git's line merge, whose result
/// git users expect.
fn group_changed(versions: &[&[Entity]]) -> bool {
    let is_opener = |e: &Entity| {
        matches!(e.kind, EntityKind::Constant | EntityKind::Type)
            && matches!(unnumbered(&e.name), "const (" | "var (" | "type (")
    };
    if !versions.iter().any(|v| v.iter().any(is_opener)) {
        return false;
    }
    let mut seen: HashMap<&str, Vec<&str>> = HashMap::new();
    for version in versions {
        let mut groups: HashMap<&str, Vec<&str>> = HashMap::new();
        let mut open = "";
        for e in version.iter() {
            if !matches!(e.kind, EntityKind::Constant | EntityKind::Type) {
                continue;
            }
            match unnumbered(&e.name) {
                "const (" | "var (" | "type (" => open = &e.name,
                "const )" | "var )" | "type )" => open = "",
                name => groups.entry(name).or_default().push(open),
            }
        }
        for (name, mut in_groups) in groups {
            in_groups.sort_unstable();
            in_groups.dedup();
            match seen.get(name) {
                Some(before) if *before != in_groups => return true,
                Some(_) => {}
                None => {
                    seen.insert(name, in_groups);
                }
            }
        }
    }
    false
}

/// `name` without the `#n` suffix tiling adds to repeated keys.
fn unnumbered(name: &str) -> &str {
    match name.rsplit_once('#') {
        Some((head, n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => head,
        _ => name,
    }
}

fn is_spec(kind: &str) -> bool {
    matches!(kind, "const_spec" | "var_spec" | "type_spec" | "type_alias")
}

/// A spec's first declared name.
fn spec_name<'a>(spec: Node, src: &'a str) -> Option<&'a str> {
    field_text(spec, "name", src)
}

/// Whether a `const` spec's value depends on its position in the group:
/// it has no value (it repeats the previous spec's expression) or its
/// value mentions `iota`.
fn order_sensitive(spec: Node, src: &str) -> bool {
    match spec.child_by_field_name("value") {
        None => true,
        Some(value) => mentions_iota(value, src),
    }
}

fn mentions_iota(node: Node, src: &str) -> bool {
    if node.kind() == "iota" || (node.kind() == "identifier" && text(node, src) == "iota") {
        return true;
    }
    let mut cursor = node.walk();
    let found = node
        .named_children(&mut cursor)
        .any(|c| mentions_iota(c, src));
    found
}

/// Whether only spaces or tabs precede `pos` on its line.
fn starts_line(bytes: &[u8], pos: usize) -> bool {
    bytes[..pos]
        .iter()
        .rev()
        .take_while(|&&b| b != b'\n')
        .all(|&b| b == b' ' || b == b'\t')
}

/// `pos` moved back over the indentation before it, if only indentation
/// precedes it on its line.
fn line_start(bytes: &[u8], pos: usize) -> usize {
    if !starts_line(bytes, pos) {
        return pos;
    }
    let mut s = pos;
    while s > 0 && matches!(bytes[s - 1], b' ' | b'\t') {
        s -= 1;
    }
    s
}

#[cfg(test)]
mod tests {
    use super::super::conformance::{assert_conflicts, assert_entity_merge, assert_tiles, named};
    use crate::merge::{merge_files_report, MergeOptions, MergeOutcome};
    use crate::{Entity, EntityKind, Language};
    use std::collections::HashMap;
    use std::path::Path;
    use EntityKind::{Constant, Function, Interstitial as Gap, Type};

    const GO: Language = Language::Go;

    fn entities(src: &str) -> Vec<(EntityKind, String, String)> {
        assert_tiles(GO, src)
            .into_iter()
            .map(|e| (e.kind, e.name, src[e.span].to_string()))
            .collect()
    }

    fn expect(src: &str, want: &[(EntityKind, &str, &str)]) {
        let got = entities(src);
        let want: Vec<_> = want
            .iter()
            .map(|(k, n, t)| (*k, n.to_string(), t.to_string()))
            .collect();
        assert_eq!(got, want, "{src}");
    }

    #[test]
    fn grouped_specs_are_one_entity_each() {
        let src = "package p\n\n// Limits.\nconst (\n\t// Min is low.\n\tMin = 1\n\tMax = 9 // high\n)\n\nvar (\n\ta, b = 1, 2\n\tc int\n)\n\ntype (\n\tID string\n\tAlias = int\n)\n";
        expect(
            src,
            &[
                (Gap, "^|const (", "package p\n\n"),
                (Constant, "const (", "// Limits.\nconst (\n"),
                (Constant, "Min", "\t// Min is low.\n\tMin = 1\n"),
                (Constant, "Max", "\tMax = 9"),
                (Gap, "Max|const )", " // high\n"),
                (Constant, "const )", ")\n"),
                (Gap, "const )|var (", "\n"),
                (Constant, "var (", "var (\n"),
                (Constant, "a", "\ta, b = 1, 2\n"),
                (Constant, "c", "\tc int\n"),
                (Constant, "var )", ")\n"),
                (Gap, "var )|type (", "\n"),
                (Type, "type (", "type (\n"),
                (Type, "ID", "\tID string\n"),
                (Type, "Alias", "\tAlias = int\n"),
                (Type, "type )", ")\n"),
            ],
        );
    }

    #[test]
    fn order_sensitive_or_inline_groups_stay_whole() {
        let cases: &[(&str, EntityKind, &str)] = &[
            // iota, alone or in an expression.
            ("const (\n\tA = iota\n\tB = iota\n)\n", Constant, "A"),
            ("const (\n\tKB = 1 << (10 * (iota + 1))\n\tMB = 2\n)\n", Constant, "KB"),
            // Implicit repetition of the previous expression.
            ("const (\n\tA = 1\n\tB\n)\n", Constant, "A"),
            // Specs sharing a line with each other or with a parenthesis.
            ("const (A = 1\n\tB = 2\n)\n", Constant, "A"),
            ("const (\n\tA = 1; B = 2\n)\n", Constant, "A"),
            ("var (x = 1\n\ty = 2\n)\n", Constant, "x"),
            ("type (\n\tT int)\n", Type, "T"),
            // An empty group names nothing.
            ("const ()\n", Gap, ""),
            // Ungrouped declarations are unchanged.
            ("const A = iota\n", Constant, "A"),
            ("var x, y = 1, 2\n", Constant, "x"),
            ("type T struct{}\n", Type, "T"),
        ];
        for (body, kind, name) in cases {
            let src = format!("package p\n\n{body}");
            let got = named(GO, &src);
            let want = if *kind == Gap {
                vec![]
            } else {
                vec![(*kind, name.to_string())]
            };
            assert_eq!(got, want, "{body}");
        }
        // The whole group is one entity.
        let src = "package p\n\nconst (\n\tA = iota\n\tB\n)\n";
        let es = entities(src);
        assert_eq!(es[1].2, "const (\n\tA = iota\n\tB\n)\n");
    }

    #[test]
    fn repeated_groups_get_numbered_keys() {
        let src = "package p\n\nconst (\n\tA = 1\n)\n\nfunc f() {}\n\nconst (\n\tB = 2\n)\n";
        let names: Vec<_> = named(GO, src).into_iter().map(|(_, n)| n).collect();
        assert_eq!(
            names,
            ["const (", "A", "const )", "f", "const (#2", "B", "const )#2"]
        );
        assert_eq!(named(GO, src)[3].0, Function);
    }

    const BASE: &str = "package p\n\nconst (\n\tRed = \"red\"\n\tBlue = \"blue\"\n)\n\nfunc f() {}\n";

    #[test]
    fn both_sides_add_different_constants_to_one_group() {
        let ours = BASE.replace("\"blue\"\n", "\"blue\"\n\tGreen = \"green\"\n");
        let theirs = BASE.replace("\"blue\"\n", "\"blue\"\n\tPink = \"pink\"\n");
        let want = BASE.replace(
            "\"blue\"\n",
            "\"blue\"\n\tGreen = \"green\"\n\tPink = \"pink\"\n",
        );
        assert_entity_merge("c.go", BASE, &ours, &theirs, &want);
        // At the top of the group, too.
        let ours = BASE.replace("(\n", "(\n\tGreen = \"green\"\n");
        let theirs = BASE.replace("(\n", "(\n\tPink = \"pink\"\n");
        let want = BASE.replace("(\n", "(\n\tGreen = \"green\"\n\tPink = \"pink\"\n");
        assert_entity_merge("c.go", BASE, &ours, &theirs, &want);
    }

    #[test]
    fn both_sides_edit_adjacent_specs() {
        let ours = BASE.replace("\"red\"", "\"RED\"");
        let theirs = BASE.replace("\"blue\"", "\"BLUE\"");
        let want = BASE.replace("\"red\"", "\"RED\"").replace("\"blue\"", "\"BLUE\"");
        assert_entity_merge("c.go", BASE, &ours, &theirs, &want);
        // The same spec edited differently still conflicts.
        let theirs = BASE.replace("\"red\"", "\"rouge\"");
        assert_conflicts("c.go", BASE, &ours, &theirs);
    }

    #[test]
    fn both_sides_add_to_var_and_type_groups() {
        let base = "package p\n\nvar (\n\tx = 1\n)\n\ntype (\n\tT int\n)\n";
        let ours = base
            .replace("x = 1\n", "x = 1\n\ty = 2\n")
            .replace("T int\n", "T int\n\tU string\n");
        let theirs = base
            .replace("x = 1\n", "x = 1\n\tz = 3\n")
            .replace("T int\n", "T int\n\tV bool\n");
        let want = base
            .replace("x = 1\n", "x = 1\n\ty = 2\n\tz = 3\n")
            .replace("T int\n", "T int\n\tU string\n\tV bool\n");
        assert_entity_merge("v.go", base, &ours, &theirs, &want);
    }

    #[test]
    fn both_sides_add_to_an_iota_group_conflict() {
        let base = "package p\n\nconst (\n\tA = iota\n\tB\n)\n";
        let ours = base.replace("\tB\n", "\tB\n\tC\n");
        let theirs = base.replace("\tB\n", "\tB\n\tD\n");
        assert_conflicts("i.go", base, &ours, &theirs);
        // Explicit iota on every spec: same.
        let base = "package p\n\nconst (\n\tA = iota\n\tB = iota\n)\n";
        let ours = base.replace("\tB = iota\n", "\tB = iota\n\tC = iota\n");
        let theirs = base.replace("\tB = iota\n", "\tB = iota\n\tD = iota\n");
        assert_conflicts("i.go", base, &ours, &theirs);
    }

    /// One side deletes a group the other adds a spec to: the spec must
    /// never be merged cleanly into a neighbouring group (a `const` turned
    /// into a `var`).
    #[test]
    fn spec_added_to_a_deleted_group_is_not_merged_cleanly() {
        let base = "package p\n\nvar (\n\tx = 1\n)\n\nconst (\n\tA = 1\n)\n\nfunc f() {}\n";
        let ours = base.replace("const (\n\tA = 1\n)\n\n", "");
        let theirs = base.replace("\tA = 1\n", "\tA = 1\n\tB = 2\n");
        for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
            let r = merge_files_report(Path::new("d.go"), base, o, t, &MergeOptions::default())
                .unwrap();
            assert!(
                !matches!(r.outcome, MergeOutcome::Clean(_)),
                "false clean merge: {r:?}"
            );
        }
    }

    /// The declaring keyword (`const`, `var` or `type`) of every
    /// `const`/`var`/`type` entity in `src`, grouped or not.
    fn keywords(src: &str) -> HashMap<String, &'static str> {
        let mut out = HashMap::new();
        let mut open = None;
        for e in crate::parse::parse_entities(GO, src).unwrap() {
            if !matches!(e.kind, Constant | Type) {
                continue;
            }
            let word = |w: &str| ["const", "var", "type"].into_iter().find(|k| *k == w);
            match e.name.split_once(' ') {
                Some((kw, "(")) => open = word(kw),
                Some((_, ")")) => open = None,
                _ => {
                    let first = src[e.span]
                        .lines()
                        .map(str::trim)
                        .find(|l| !l.is_empty() && !l.starts_with("//"))
                        .and_then(|l| l.split_whitespace().next())
                        .and_then(word);
                    if let Some(kw) = open.or(first) {
                        out.insert(e.name.clone(), kw);
                    }
                }
            }
        }
        out
    }

    /// Merge both ways round. Each result must be a conflict, or clean and
    /// byte-identical to git's line merge, or clean with every declaration
    /// keeping the keyword (`const`/`var`/`type`) the side that last changed
    /// it gave it. Returns whether either result was clean.
    fn never_cleaner_than_git(base: &str, ours: &str, theirs: &str) -> bool {
        let mut clean = false;
        let kb = keywords(base);
        for (o, t) in [(ours, theirs), (theirs, ours)] {
            let r = merge_files_report(Path::new("g.go"), base, o, t, &MergeOptions::default())
                .unwrap();
            let MergeOutcome::Clean(text) = &r.outcome else {
                continue;
            };
            clean = true;
            let git = crate::line::merge_lines(base, o, t, &Default::default());
            if git.is_clean() && git.text == *text {
                continue;
            }
            // `git merge` (histogram) produces this result itself: the line
            // fallback may return it where `git merge-file` conflicts.
            let histogram = crate::line::MergeOptions {
                diff_algorithm: crate::line::DiffAlgorithm::Histogram,
                ..Default::default()
            };
            let hist =
                crate::line::merge_lines_with_options(base, o, t, &Default::default(), &histogram);
            if matches!(r.strategy, crate::merge::MergeStrategy::Line(_))
                && hist.is_clean()
                && hist.text == *text
            {
                continue;
            }
            let (ko, kt) = (keywords(o), keywords(t));
            for (name, kw) in keywords(text) {
                let (bo, bt) = (ko.get(&name), kt.get(&name));
                let want = match (bo, bt) {
                    (Some(a), Some(b)) if a != b => {
                        if kb.get(&name) == Some(a) {
                            Some(b)
                        } else {
                            Some(a)
                        }
                    }
                    (a, b) => a.or(b),
                };
                assert_eq!(
                    want,
                    Some(&kw),
                    "{name} changed keyword ({:?}):\nbase:\n{base}\nours:\n{o}\ntheirs:\n{t}\ngot:\n{text}\ngit:\n{}",
                    r.strategy,
                    git.text
                );
            }
        }
        clean
    }

    /// The false clean merge this guards against: ours moves every spec of
    /// a `const` group into a `var` group (deleting the `const` group),
    /// theirs adds a spec right after one of the moved specs. The new spec
    /// used to follow its neighbour into the `var` group, a `const`
    /// silently becoming a `var`; git conflicts here, so must we.
    #[test]
    fn spec_added_next_to_specs_moved_to_another_group_conflicts() {
        let base = "package p\n\nconst (\n\tA = 1\n\tB = 2\n)\n\nvar (\n\tx = 1\n)\n\nfunc f() {}\n";
        let ours = "package p\n\nvar (\n\tx = 1\n\tA = 1\n\tB = 2\n)\n\nfunc f() {}\n";
        let theirs = base.replace("\tA = 1\n", "\tA = 1\n\tC = 3\n");
        for (o, t) in [(ours, theirs.as_str()), (&theirs, ours)] {
            let r = merge_files_report(Path::new("m.go"), base, o, t, &MergeOptions::default())
                .unwrap();
            assert!(
                !matches!(r.outcome, MergeOutcome::Clean(_)),
                "false clean merge: {r:?}"
            );
        }
        assert!(!never_cleaner_than_git(base, ours, &theirs));
        // With the var group first, git's own line merge is clean (and moves
        // `C` into the var group too); we may only match it exactly.
        let base = "package p\n\nvar (\n\tx = 1\n)\n\nconst (\n\tA = 1\n\tB = 2\n)\n\nfunc f() {}\n";
        let theirs = base.replace("\tA = 1\n", "\tA = 1\n\tC = 3\n");
        never_cleaner_than_git(base, ours, &theirs);
    }

    /// Property-style: every way one side can move, dissolve, delete or
    /// re-key a group, against every way the other side can touch that
    /// group's specs, with the groups in either order: never a clean merge
    /// git wouldn't produce.
    #[test]
    fn group_changes_never_merge_cleaner_than_git() {
        let consts = "const (\n\tA = 1\n\tB = 2\n)\n";
        let vars = "var (\n\tx = 1\n)\n";
        let tail = "\nfunc f() {}\n";
        for const_first in [false, true] {
            let file = |c: &str, v: &str| {
                let (first, second) = if const_first { (c, v) } else { (v, c) };
                format!("package p\n\n{first}\n{second}{tail}")
            };
            let base = file(consts, vars);
            let group_changes = [
                // Every spec moved into the var group, const group gone.
                file("", "var (\n\tx = 1\n\tA = 1\n\tB = 2\n)\n"),
                // Only A moved.
                file("const (\n\tB = 2\n)\n", "var (\n\tx = 1\n\tA = 1\n)\n"),
                // Moved into the var group at its top.
                file("", "var (\n\tA = 1\n\tB = 2\n\tx = 1\n)\n"),
                // Dissolved into top-level declarations.
                file("const A = 1\nconst B = 2\n", vars),
                // Dissolved into top-level vars.
                file("var A = 1\nvar B = 2\n", vars),
                // Deleted.
                file("", vars),
                // Keyword changed in place.
                file("var (\n\tA = 1\n\tB = 2\n)\n", vars),
                // Turned into an iota group (kept whole).
                file("const (\n\tA = iota + 1\n\tB = 2\n)\n", vars),
                // Split into two const groups.
                file("const (\n\tA = 1\n)\n\nconst (\n\tB = 2\n)\n", vars),
                // A new const group added before it.
                format!("package p\n\nconst (\n\tZ = 0\n)\n\n{}", &base["package p\n\n".len()..]),
            ];
            let spec_changes = [
                base.replace("\tA = 1\n", "\tA = 1\n\tC = 3\n"),
                base.replace("\tB = 2\n", "\tB = 2\n\tC = 3\n"),
                base.replace("const (\n", "const (\n\tC = 3\n"),
                base.replace("\tA = 1\n", "\tA = 10\n"),
                base.replace("\tB = 2\n", "\tB = 20\n"),
                base.replace("\tB = 2\n", ""),
                base.replace("\tx = 1\n", "\tx = 1\n\ty = 2\n"),
                base.replace("func f() {}", "func f() { _ = A }"),
            ];
            for ours in &group_changes {
                for theirs in &spec_changes {
                    never_cleaner_than_git(&base, ours, theirs);
                }
                // Two different group changes against each other, too.
                for other in &group_changes {
                    never_cleaner_than_git(&base, ours, other);
                }
            }
        }
    }

    /// Unrelated changes on the other side still merge entity by entity
    /// when nothing changes group.
    #[test]
    fn group_check_leaves_ordinary_merges_alone() {
        let base = "package p\n\nvar (\n\tx = 1\n)\n\nconst (\n\tA = 1\n)\n\nfunc f() {}\n";
        let ours = base.replace("\tA = 1\n", "\tA = 1\n\tB = 2\n");
        let theirs = base.replace("\tx = 1\n", "\tx = 1\n\t_ = 0\n");
        let want = ours.replace("\tx = 1\n", "\tx = 1\n\t_ = 0\n");
        assert_entity_merge("o.go", base, &ours, &theirs, &want);
    }

    /// Each side adds a spec to a different group: clean.
    #[test]
    fn each_side_adds_to_a_different_group() {
        let base = "package p\n\nvar (\n\tx = 1\n)\n\nconst (\n\tA = 1\n)\n";
        let ours = base.replace("\tx = 1\n", "\tx = 1\n\ty = 2\n");
        let theirs = base.replace("\tA = 1\n", "\tA = 1\n\tB = 2\n");
        let want = base
            .replace("\tx = 1\n", "\tx = 1\n\ty = 2\n")
            .replace("\tA = 1\n", "\tA = 1\n\tB = 2\n");
        assert_entity_merge("g.go", base, &ours, &theirs, &want);
    }

    #[test]
    fn trailing_nolint_comment_extended_on_one_side_merges() {
        let base = "package p\n\nfunc closeFile(f *os.File) {\n\tdefer f.Close()\n}\n";
        let ours = base.replace(
            "\tdefer f.Close()\n",
            "\tdefer f.Close() //nolint:errcheck\n",
        );
        let theirs = base.replace(
            "\tdefer f.Close()\n",
            "\tdefer f.Close() //nolint:errcheck // why\n",
        );
        let want = base.replace(
            "\tdefer f.Close()\n",
            "\tdefer f.Close() //nolint:errcheck // why\n",
        );
        assert_entity_merge("g.go", base, &ours, &theirs, &want);
        assert_entity_merge("g.go", base, &theirs, &ours, &want);

        // Removing the existing comment on one side is not an extension of
        // the other side's comment and must remain a conflict.
        assert_conflicts("g.go", &ours, base, &theirs);
        assert_conflicts("g.go", &ours, &theirs, base);
    }

    // Struct and interface members (see `Body`).

    #[test]
    fn struct_fields_and_interface_methods_are_members() {
        let src = "package p\n\n// Config configures.\ntype Config struct {\n\t// Name names.\n\tName string `json:\"name\"` // the name\n\tX, Y int\n\n\t*Logger\n\tio.Reader\n\tList[int]\n}\n\ntype Store interface {\n\tio.Closer\n\t// Get gets.\n\tGet(k string) (string, error)\n}\n\nfunc (c Config) Name2() {}\n";
        expect(
            src,
            &[
                (Gap, "^|Config", "package p\n\n"),
                (Type, "Config", "// Config configures.\ntype Config struct {\n"),
                (
                    Type,
                    "Config.Name",
                    "\t// Name names.\n\tName string `json:\"name\"` // the name\n",
                ),
                (Type, "Config.X", "\tX, Y int\n"),
                (Gap, "Config.X|Config.Logger", "\n"),
                (Type, "Config.Logger", "\t*Logger\n"),
                (Type, "Config.Reader", "\tio.Reader\n"),
                (Type, "Config.List", "\tList[int]\n"),
                (Type, "Config }", "}\n"),
                (Gap, "Config }|Store", "\n"),
                (Type, "Store", "type Store interface {\n"),
                (Type, "Store.io.Closer", "\tio.Closer\n"),
                (Type, "Store.Get", "\t// Get gets.\n\tGet(k string) (string, error)\n"),
                (Type, "Store }", "}\n"),
                (Gap, "Store }|Config.Name2", "\n"),
                (
                    crate::EntityKind::Method,
                    "Config.Name2",
                    "func (c Config) Name2() {}\n",
                ),
            ],
        );
        // An empty multi-line body: opener and closer.
        let names: Vec<_> = named(GO, "package p\n\ntype E struct {\n}\n")
            .into_iter()
            .map(|(_, n)| n)
            .collect();
        assert_eq!(names, ["E", "E }"]);
    }

    #[test]
    fn bodies_that_cannot_be_split_stay_whole() {
        let cases = [
            "type T struct{}\n",
            "type T struct{ v int }\n",
            "type T struct {\n\tA int; B int\n}\n",
            "type T struct { A int\n}\n",
            "type T struct {\n\tA int }\n",
            // Duplicate member names.
            "type T struct {\n\tA int\n\tA string\n}\n",
            "type T struct {\n\tA, B int\n\tB string\n}\n",
            "type T struct {\n\tpkg.Logger\n\tother.Logger\n}\n",
            // Constraint unions.
            "type T interface {\n\t~int | ~string\n}\n",
            "type T interface {\n\tint | string\n}\n",
            // Aliases and other types.
            "type T = struct {\n\tA int\n}\n",
            "type T map[string]int\n",
        ];
        for body in cases {
            let src = format!("package p\n\n{body}");
            assert_eq!(named(GO, &src), vec![(Type, "T".to_string())], "{body}");
        }
        // In a `type ( ... )` group, too.
        for body in cases.iter().filter_map(|c| c.strip_prefix("type ")) {
            let src = format!("package p\n\ntype (\n\t{}\n)\n", body.replace('\n', "\n\t"));
            let names: Vec<_> = named(GO, &src).into_iter().map(|(_, n)| n).collect();
            assert_eq!(names, ["type (", "T", "type )"], "{src}");
        }
    }

    #[test]
    fn grouped_struct_and_interface_types_are_split_too() {
        let src = "package p\n\ntype (\n\tID string\n\n\t// Config configures.\n\tConfig struct {\n\t\tName string `json:\"name\"` // the name\n\t\t*Logger\n\t}\n\tStore interface {\n\t\tGet(k string) string\n\t}\n\tAlias = int\n)\n";
        expect(
            src,
            &[
                (Gap, "^|type (", "package p\n\n"),
                (Type, "type (", "type (\n"),
                (Type, "ID", "\tID string\n"),
                (Gap, "ID|Config", "\n"),
                (Type, "Config", "\t// Config configures.\n\tConfig struct {\n"),
                (
                    Type,
                    "Config.Name",
                    "\t\tName string `json:\"name\"` // the name\n",
                ),
                (Type, "Config.Logger", "\t\t*Logger\n"),
                (Type, "Config }", "\t}\n"),
                (Type, "Store", "\tStore interface {\n"),
                (Type, "Store.Get", "\t\tGet(k string) string\n"),
                (Type, "Store }", "\t}\n"),
                (Type, "Alias", "\tAlias = int\n"),
                (Type, "type )", ")\n"),
            ],
        );
    }

    const GROUPED: &str = "package p\n\ntype (\n\tID string\n\n\t// Config configures.\n\tConfig struct {\n\t\tName string `json:\"name\"`\n\t\tPort int    `json:\"port\"`\n\t}\n\n\tStore interface {\n\t\tGet(k string) string\n\t}\n)\n\nfunc f() {}\n";

    #[test]
    fn grouped_types_merge_member_by_member() {
        let port = "`json:\"port\"`\n";
        // Both add a field at the end: ours then theirs, where git conflicts.
        let ours = GROUPED.replace(port, &format!("{port}\t\tHost string\n"));
        let theirs = GROUPED.replace(port, &format!("{port}\t\tDebug bool // verbose\n"));
        let want = GROUPED.replace(
            port,
            &format!("{port}\t\tHost string\n\t\tDebug bool // verbose\n"),
        );
        assert!(!crate::line::merge_lines(GROUPED, &ours, &theirs, &Default::default()).is_clean());
        assert_entity_merge("g.go", GROUPED, &ours, &theirs, &want);
        // Edits to different fields merge.
        let ours = GROUPED.replace("`json:\"name\"`", "`json:\"name,omitempty\"`");
        let theirs = GROUPED.replace("Port int ", "Port uint");
        let want = ours.replace("Port int ", "Port uint");
        assert_entity_merge("g.go", GROUPED, &ours, &theirs, &want);
        // The same field edited two ways conflicts.
        let theirs = GROUPED.replace("`json:\"name\"`", "`json:\"n\"`");
        assert_conflicts("g.go", GROUPED, &ours, &theirs);
        // Interface methods added on both sides, next to a new spec.
        let get = "Get(k string) string\n";
        let ours = GROUPED.replace(get, &format!("{get}\t\tPut(k, v string)\n"));
        let theirs = GROUPED
            .replace(get, &format!("{get}\t\tDelete(k string)\n"))
            .replace("\tID string\n", "\tID string\n\tName string\n");
        let want = GROUPED
            .replace(
                get,
                &format!("{get}\t\tPut(k, v string)\n\t\tDelete(k string)\n"),
            )
            .replace("\tID string\n", "\tID string\n\tName string\n");
        assert_entity_merge("g.go", GROUPED, &ours, &theirs, &want);
        // A header doc edit alongside a field add.
        let ours = GROUPED.replace("// Config configures.", "// Config holds settings.");
        let theirs = GROUPED.replace(port, &format!("{port}\t\tHost string\n"));
        let want = ours.replace(port, &format!("{port}\t\tHost string\n"));
        assert_entity_merge("g.go", GROUPED, &ours, &theirs, &want);
    }

    /// A field one side adds to a grouped struct must never land in the
    /// wrong type, group or place when the other side moves, deletes,
    /// renames or reformats that struct or its group.
    #[test]
    fn grouped_struct_changes_never_merge_a_field_into_the_wrong_place() {
        let base = "package p\n\ntype (\n\tA struct {\n\t\tX int\n\t\tY int\n\t}\n\n\tB struct {\n\t\tZ int\n\t}\n)\n\nfunc f() {}\n";
        let struct_changes: Vec<String> = vec![
            // A deleted.
            base.replace("\tA struct {\n\t\tX int\n\t\tY int\n\t}\n\n", ""),
            // A renamed.
            base.replace("\tA struct", "\tC struct"),
            // A's fields moved into B.
            "package p\n\ntype (\n\tB struct {\n\t\tZ int\n\t\tX int\n\t\tY int\n\t}\n)\n\nfunc f() {}\n".into(),
            // A moved out of the group, to top level.
            "package p\n\ntype A struct {\n\tX int\n\tY int\n}\n\ntype (\n\tB struct {\n\t\tZ int\n\t}\n)\n\nfunc f() {}\n".into(),
            // The group dissolved into lone declarations.
            "package p\n\ntype A struct {\n\tX int\n\tY int\n}\n\ntype B struct {\n\tZ int\n}\n\nfunc f() {}\n".into(),
            // The whole group deleted.
            "package p\n\nfunc f() {}\n".into(),
            // A reformatted onto one line.
            base.replace("struct {\n\t\tX int\n\t\tY int\n\t}", "struct{ X, Y int }"),
            // A turned into an interface.
            base.replace(
                "A struct {\n\t\tX int\n\t\tY int\n\t}",
                "A interface {\n\t\tX()\n\t}",
            ),
            // A's fields reordered.
            base.replace("\t\tX int\n\t\tY int\n", "\t\tY int\n\t\tX int\n"),
            // B deleted.
            base.replace("\n\tB struct {\n\t\tZ int\n\t}\n", ""),
        ];
        let field_changes = [
            base.replace("\t\tX int\n", "\t\tX int\n\t\tW int\n"),
            base.replace("\t\tY int\n", "\t\tY int\n\t\tW int\n"),
            base.replace("A struct {\n", "A struct {\n\t\tW int\n"),
            base.replace("\t\tX int\n", "\t\tX int64\n"),
            base.replace("\t\tY int\n", ""),
            base.replace("\t\tZ int\n", "\t\tZ int\n\t\tW int\n"),
        ];
        for ours in &struct_changes {
            for theirs in &field_changes {
                never_wrong(base, ours, theirs);
            }
            for other in &struct_changes {
                never_wrong(base, ours, other);
            }
        }
        // A deleted, moved out of the group, or the group deleted, while
        // the other side adds a field to A: never clean.
        for gone in [&struct_changes[0], &struct_changes[3], &struct_changes[5]] {
            for theirs in &field_changes[..3] {
                for (o, t) in [(gone, theirs), (theirs, gone)] {
                    let r =
                        merge_files_report(Path::new("d.go"), base, o, t, &MergeOptions::default())
                            .unwrap();
                    assert!(
                        !matches!(r.outcome, MergeOutcome::Clean(_)),
                        "false clean merge: {r:?}"
                    );
                }
            }
        }
    }

    const CFG: &str = "package p\n\n// Config configures.\ntype Config struct {\n\tName string `json:\"name\"`\n\tPort int    `json:\"port\"`\n}\n\nfunc (c Config) Addr() string {\n\treturn c.Name\n}\n";

    #[test]
    fn both_sides_add_fields_at_the_end_ours_then_theirs() {
        let ours = CFG.replace(
            "`json:\"port\"`\n",
            "`json:\"port\"`\n\tHost string `json:\"host\"`\n",
        );
        let theirs = CFG.replace(
            "`json:\"port\"`\n",
            "`json:\"port\"`\n\tDebug bool `json:\"debug\"` // verbose logs\n",
        );
        let want = CFG.replace(
            "`json:\"port\"`\n",
            "`json:\"port\"`\n\tHost string `json:\"host\"`\n\tDebug bool `json:\"debug\"` // verbose logs\n",
        );
        assert_entity_merge("c.go", CFG, &ours, &theirs, &want);
        // The other way round, theirs' field comes second.
        let want = CFG.replace(
            "`json:\"port\"`\n",
            "`json:\"port\"`\n\tDebug bool `json:\"debug\"` // verbose logs\n\tHost string `json:\"host\"`\n",
        );
        assert_entity_merge("c.go", CFG, &theirs, &ours, &want);
        // At the top of the struct, too.
        let ours = CFG.replace("struct {\n", "struct {\n\tA int\n");
        let theirs = CFG.replace("struct {\n", "struct {\n\tB int\n");
        let want = CFG.replace("struct {\n", "struct {\n\tA int\n\tB int\n");
        assert_entity_merge("c.go", CFG, &ours, &theirs, &want);
    }

    #[test]
    fn edits_to_different_fields_merge_and_to_one_field_conflict() {
        // Tag edit on one field, type edit on another.
        let ours = CFG.replace("`json:\"name\"`", "`json:\"name,omitempty\"`");
        let theirs = CFG.replace("Port int ", "Port uint");
        let want = ours.replace("Port int ", "Port uint");
        assert_entity_merge("c.go", CFG, &ours, &theirs, &want);
        // Both edit the same field's tag differently.
        let theirs = CFG.replace("`json:\"name\"`", "`json:\"n\"`");
        assert_conflicts("c.go", CFG, &ours, &theirs);
        // A tag edit against a type edit of the same field.
        let theirs = CFG.replace("Name string", "Name []byte");
        assert_conflicts("c.go", CFG, &ours, &theirs);
        // One side adds a trailing comment, the other edits the tag.
        let theirs = CFG.replace("`json:\"name\"`\n", "`json:\"name\"` // shown\n");
        assert_conflicts("c.go", CFG, &ours, &theirs);
    }

    #[test]
    fn both_sides_add_the_same_field() {
        let add = |field: &str| {
            CFG.replace(
                "`json:\"port\"`\n",
                &format!("`json:\"port\"`\n\t{field}\n"),
            )
        };
        // Identically (ours also adds a field at the top): kept once.
        let ours = add("Host string");
        let top = ours.replace("struct {\n", "struct {\n\tID int\n");
        assert_entity_merge("c.go", CFG, &top, &ours, &top);
        // Differently: a conflict.
        assert_conflicts("c.go", CFG, &ours, &add("Host []byte"));
    }

    #[test]
    fn header_edits_merge_with_member_edits() {
        // A doc comment and type parameters on the header, a field below.
        let base = "package p\n\n// List is a list.\ntype List[T any] struct {\n\titems []T\n}\n";
        let ours = base.replace("// List is a list.", "// List is an ordered list.");
        let theirs = base.replace("\titems []T\n", "\titems []T\n\tn int\n");
        let want = ours.replace("\titems []T\n", "\titems []T\n\tn int\n");
        assert_entity_merge("l.go", base, &ours, &theirs, &want);
    }

    #[test]
    fn renaming_a_field_while_the_other_side_adds_one() {
        let ours = CFG.replace("\tName string `json:\"name\"`", "\tHost string `json:\"name\"`");
        let theirs = CFG.replace(
            "`json:\"port\"`\n",
            "`json:\"port\"`\n\tDebug bool `json:\"debug\"`\n",
        );
        let want = ours.replace(
            "`json:\"port\"`\n",
            "`json:\"port\"`\n\tDebug bool `json:\"debug\"`\n",
        );
        assert_entity_merge("c.go", CFG, &ours, &theirs, &want);
        assert_entity_merge("c.go", CFG, &theirs, &ours, &want);
        // Added right after the renamed field.
        let theirs = CFG.replace(
            "`json:\"name\"`\n",
            "`json:\"name\"`\n\tDebug bool `json:\"debug\"`\n",
        );
        let want = ours.replace(
            "`json:\"name\"`\n",
            "`json:\"name\"`\n\tDebug bool `json:\"debug\"`\n",
        );
        assert_entity_merge("c.go", CFG, &ours, &theirs, &want);
    }

    #[test]
    fn interface_methods_merge_as_members() {
        let base = "package p\n\ntype Store interface {\n\tGet(k string) string\n}\n";
        let ours = base.replace("string\n}", "string\n\tPut(k, v string)\n}");
        let theirs = base.replace("string\n}", "string\n\tDelete(k string)\n}");
        let want = base.replace("string\n}", "string\n\tPut(k, v string)\n\tDelete(k string)\n}");
        assert_entity_merge("s.go", base, &ours, &theirs, &want);
        // The same method changed two ways.
        let ours = base.replace("Get(k string) string", "Get(k string) (string, bool)");
        let theirs = base.replace("Get(k string) string", "Get(ctx context.Context, k string) string");
        assert_conflicts("s.go", base, &ours, &theirs);
    }

    /// Every struct or interface member of `src`, by key, with its text.
    fn members(src: &str) -> HashMap<String, String> {
        crate::parse::parse_entities(GO, src)
            .unwrap()
            .into_iter()
            .filter(|e| e.kind == Type && e.name.contains('.'))
            .map(|e| (e.name, src[e.span].to_string()))
            .collect()
    }

    /// Whether a clean `merged` keeps every member right, judged member by
    /// member: one both sides have is kept (with the text the side that
    /// changed it gave it), one a side added is kept, one a side deleted is
    /// gone and was not changed by the other side.
    fn members_sound(base: &str, ours: &str, theirs: &str, merged: &str) -> Result<(), String> {
        let (b, o, t, r) = (members(base), members(ours), members(theirs), members(merged));
        let mut keys: Vec<&String> = b.keys().chain(o.keys()).chain(t.keys()).collect();
        keys.extend(r.keys());
        keys.sort();
        keys.dedup();
        for k in keys {
            let (kb, ko, kt, kr) = (b.get(k), o.get(k), t.get(k), r.get(k));
            let want = match (ko, kt) {
                (Some(x), Some(y)) if x == y => Some(x),
                (Some(x), Some(y)) if Some(x) == kb => Some(y),
                (Some(x), Some(y)) if Some(y) == kb => Some(x),
                (Some(_), Some(_)) => return Err(format!("{k}: both changed")),
                (Some(x), None) | (None, Some(x)) if kb.is_none() => Some(x),
                (Some(x), None) | (None, Some(x)) if Some(x) == kb => None,
                (Some(_), None) | (None, Some(_)) => {
                    return Err(format!("{k}: deleted and changed"))
                }
                (None, None) => None,
            };
            if kr != want {
                return Err(format!("{k}: got {kr:?}, want {want:?}"));
            }
        }
        Ok(())
    }

    /// Merge both ways round; a clean result must equal git's own line
    /// merge or keep every member right ([`members_sound`]).
    fn never_wrong(base: &str, ours: &str, theirs: &str) {
        for (o, t) in [(ours, theirs), (theirs, ours)] {
            let r = merge_files_report(Path::new("s.go"), base, o, t, &MergeOptions::default())
                .unwrap();
            let MergeOutcome::Clean(text) = &r.outcome else {
                continue;
            };
            let git = crate::line::merge_lines(base, o, t, &Default::default());
            let histogram = crate::line::MergeOptions {
                diff_algorithm: crate::line::DiffAlgorithm::Histogram,
                ..Default::default()
            };
            let hist =
                crate::line::merge_lines_with_options(base, o, t, &Default::default(), &histogram);
            if (git.is_clean() && git.text == *text) || (hist.is_clean() && hist.text == *text) {
                continue;
            }
            if let Err(why) = members_sound(base, o, t, text) {
                panic!(
                    "wrong clean merge ({:?}): {why}\nbase:\n{base}\nours:\n{o}\ntheirs:\n{t}\ngot:\n{text}",
                    r.strategy
                );
            }
        }
    }

    /// A field one side adds must never land in another type, nor at top
    /// level, when the other side deleted, renamed, reformatted or emptied
    /// its type, or moved its fields elsewhere.
    #[test]
    fn struct_changes_never_merge_a_field_into_the_wrong_place() {
        let base = "package p\n\ntype A struct {\n\tX int\n\tY int\n}\n\ntype B struct {\n\tZ int\n}\n\nfunc f() {}\n";
        let struct_changes = [
            // A deleted.
            base.replace("type A struct {\n\tX int\n\tY int\n}\n\n", ""),
            // A renamed.
            base.replace("type A struct", "type C struct"),
            // A's fields moved into B.
            "package p\n\ntype B struct {\n\tZ int\n\tX int\n\tY int\n}\n\nfunc f() {}\n".into(),
            // A's fields moved into B, at its top.
            "package p\n\ntype B struct {\n\tX int\n\tY int\n\tZ int\n}\n\nfunc f() {}\n".into(),
            // A reformatted onto one line.
            base.replace("struct {\n\tX int\n\tY int\n}", "struct{ X, Y int }"),
            // A turned into an interface.
            base.replace("type A struct {\n\tX int\n\tY int\n}", "type A interface {\n\tX()\n}"),
            // A's fields reordered.
            base.replace("\tX int\n\tY int\n", "\tY int\n\tX int\n"),
            // B deleted.
            base.replace("type B struct {\n\tZ int\n}\n\n", ""),
        ];
        let field_changes = [
            base.replace("\tX int\n", "\tX int\n\tW int\n"),
            base.replace("\tY int\n", "\tY int\n\tW int\n"),
            base.replace("A struct {\n", "A struct {\n\tW int\n"),
            base.replace("\tX int\n", "\tX int64\n"),
            base.replace("\tY int\n", ""),
            base.replace("\tZ int\n", "\tZ int\n\tW int\n"),
        ];
        for ours in &struct_changes {
            for theirs in &field_changes {
                never_wrong(base, ours, theirs);
            }
            for other in &struct_changes {
                never_wrong(base, ours, other);
            }
        }
        // A deleted while the other side adds a field to it: never clean.
        for theirs in &field_changes[..3] {
            for (o, t) in [(&struct_changes[0], theirs), (theirs, &struct_changes[0])] {
                let r = merge_files_report(Path::new("d.go"), base, o, t, &MergeOptions::default())
                    .unwrap();
                assert!(
                    !matches!(r.outcome, MergeOutcome::Clean(_)),
                    "false clean merge: {r:?}"
                );
            }
        }
    }

    #[test]
    fn members_changed_catches_moves_and_reorders() {
        let parse = |s: &str| crate::parse::parse_entities(GO, s).unwrap();
        let base = parse("package p\n\ntype A struct {\n\tX int\n\tY int\n}\n");
        let swapped = parse("package p\n\ntype A struct {\n\tY int\n\tX int\n}\n");
        let moved = parse("package p\n\ntype B struct {\n\tX int\n\tY int\n}\n");
        let whole = parse("package p\n\ntype A struct{ X, Y int }\n");
        let added = parse("package p\n\ntype A struct {\n\tX int\n\tW int\n\tY int\n}\n");
        let v = |r: &[Vec<Entity>; 4]| super::members_changed(&[&r[0], &r[1], &r[2], &r[3]]);
        // Unchanged, or one side's reorder kept.
        assert!(!v(&[base.clone(), base.clone(), base.clone(), base.clone()]));
        assert!(!v(&[base.clone(), swapped.clone(), base.clone(), swapped.clone()]));
        assert!(!v(&[base.clone(), added.clone(), base.clone(), added.clone()]));
        // An order neither side has.
        assert!(v(&[base.clone(), base.clone(), base.clone(), swapped.clone()]));
        // Members neither side has.
        assert!(v(&[base.clone(), base.clone(), base.clone(), moved.clone()]));
        // Split in one version, whole in another.
        assert!(v(&[base.clone(), whole.clone(), base.clone(), base.clone()]));
        // A grouped struct's field left as a spec of the group (`W int`).
        let grouped = parse("package p\n\ntype (\n\tA struct {\n\t\tX int\n\t}\n)\n");
        let gone = parse("package p\n\ntype (\n)\n");
        let added = parse("package p\n\ntype (\n\tA struct {\n\t\tX int\n\t\tW int\n\t}\n)\n");
        let stray = parse("package p\n\ntype (\n\t\tW int\n)\n");
        assert!(!v(&[grouped.clone(), grouped.clone(), added.clone(), added.clone()]));
        assert!(v(&[grouped, gone, added, stray]));
        // No struct members anywhere: nothing to check.
        let flat = parse("package p\n\nfunc f() {}\n");
        assert!(!v(&[flat.clone(), flat.clone(), flat.clone(), flat]));
    }

    #[test]
    fn members_changed_allows_any_order_beside_a_qualified_embed() {
        let parse = |body: &str| {
            crate::parse::parse_entities(GO, &format!("package p\n\ntype A {body}\n")).unwrap()
        };
        // Whether a result is refused when both sides are `side`.
        let refused = |side: &str, result: &str| {
            let (side, result) = (parse(side), parse(result));
            super::members_changed(&[&side, &side, &side, &result])
        };
        let interface = "interface {\n\ta.Reader\n\tB() int\n\tC() int\n}";
        assert!(!refused(interface, "interface {\n\tC() int\n\tB() int\n\ta.Reader\n}"));
        // A member neither side has.
        assert!(refused(
            interface,
            "interface {\n\ta.Reader\n\tB() int\n\tC() int\n\tD() int\n}"
        ));
        // Struct field order is layout.
        assert!(refused(
            "struct {\n\ta.Reader\n\tB int\n}",
            "struct {\n\tB int\n\ta.Reader\n}"
        ));
    }

    #[test]
    fn a_declaration_may_end_the_file_without_a_newline() {
        for src in [
            "package p\n\ntype T struct {\n\tX int\n}",
            "package p\nvar x = 1 // é",
            "package p\r\n\r\nconst X = 1\r",
        ] {
            let parsed = crate::parse::parse_with_tree(GO, src).unwrap();
            // No node reaches past the source: callers slice it by them.
            let root = parsed.tree.root_node();
            assert_eq!(root.end_byte(), src.len(), "{src:?}");
            let mut stack = vec![root];
            while let Some(node) = stack.pop() {
                assert!(src.get(node.byte_range()).is_some(), "{node:?} in {src:?}");
                stack.extend((0..node.child_count()).filter_map(|i| node.child(i as u32)));
            }
            let point = tree_sitter::Point {
                row: src.matches('\n').count(),
                column: src.len() - src.rfind('\n').unwrap() - 1,
            };
            assert_eq!(root.end_position(), point, "{src:?}");
        }
        // Such a file merges by entity: a field on one side, a function on
        // the other.
        assert_entity_merge(
            "p.go",
            "package p\n\ntype T struct {\n\tX int\n}",
            "package p\n\ntype T struct {\n\tX int\n\tY int\n}",
            "package p\n\nfunc f() {}\n\ntype T struct {\n\tX int\n}",
            "package p\n\nfunc f() {}\n\ntype T struct {\n\tX int\n\tY int\n}",
        );
    }
}
