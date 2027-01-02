//! Entity matching across base/ours/theirs. Owned by `swarm/seed/030-entity-matching.md`.
//!
//! [`match_entities`] pairs up the entities of the three versions of a file
//! and classifies, for each side, how the entity changed relative to base:
//!
//! 1. Entities are matched by key `(kind, name)`.
//! 2. Named entities left over on one side are matched to leftover base
//!    entities of the same kind by body similarity ([`MatchOptions::rename_threshold`]),
//!    which detects renames. The old name is ignored when comparing bodies
//!    (unless the line that holds it is still the same, as a doc comment's),
//!    and so is whatever the language pack's body normaliser drops (e.g.
//!    comment-only lines). Normalised text only scores rename candidates;
//!    it never decides Unchanged vs Modified and never reaches merged output.
//!    Each language pack may set its own options
//!    ([`MatchOptions::for_language`]).
//!    A function or method both sides replaced in place, each under another
//!    name, needs less similarity to be a rename on both.
//!    A Rust `impl` in which one side gave a lifetime another name is the same
//!    `impl`, and so are its members (`matching/renamed_lifetimes.rs`).
//! 3. Entities added on both sides with the same key are matched to each other.
//! 4. A matched entity whose text is unchanged but whose position relative to
//!    the other matched entities changed is [`Change::Moved`].
//!
//! The output follows the "ours" layout. Entities that ours lacks (added or
//! kept by theirs only, or deleted on both sides) follow their nearest
//! preceding anchor: the closest earlier entity, in that version's order, that
//! ours also has. A top-level addition skips an anchor that ours renamed and
//! moved: the rename may be a guess (one definition deleted, a look-alike
//! added elsewhere), and the addition belongs where its side put it.

use crate::merge::COMMENT;
use crate::parse::{split_member, BLOCK_SEP};
use crate::{Entity, EntityKind, Language};
use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};

mod renamed_lifetimes;

/// The source text of the three versions, which entity spans index into.
#[derive(Debug, Clone, Copy)]
pub struct Sources<'a> {
    pub base: &'a str,
    pub ours: &'a str,
    pub theirs: &'a str,
}

/// Tuning for [`match_entities_with`].
#[derive(Debug, Clone, Copy)]
pub struct MatchOptions {
    /// Minimum body similarity, in `0.0..=1.0`, for an unmatched entity to
    /// count as a rename of a base entity.
    pub rename_threshold: f64,
    /// The language whose pack's body normaliser (`LanguagePack::normalize_body`)
    /// is applied to rename candidates before their similarity is scored.
    /// `None` compares bodies as written. [`for_language`](Self::for_language)
    /// sets it. It only affects which entities pair up as renames: change
    /// classification and merged output always use the real text.
    pub normalize_with: Option<Language>,
}

impl Default for MatchOptions {
    fn default() -> Self {
        Self {
            rename_threshold: 0.8,
            normalize_with: None,
        }
    }
}

impl MatchOptions {
    /// The options `lang`'s pack asks for ([`crate::parse`]'s
    /// `LanguagePack::match_options`), or the default if no pack is
    /// registered. An out-of-range threshold from a pack is replaced by the
    /// default, so a bad pack can't make every entity look like a rename.
    pub fn for_language(lang: Language) -> Self {
        let mut opts = lang
            .pack()
            .map(|p| p.match_options())
            .unwrap_or_default()
            .checked();
        opts.normalize_with = Some(lang);
        opts
    }

    /// `body` as the configured pack normalises it for rename scoring. A
    /// normaliser that leaves nothing but whitespace is ignored, so two
    /// bodies it empties can't score as identical.
    pub(crate) fn normalize_body<'a>(&self, body: &'a str) -> Cow<'a, str> {
        let Some(pack) = self.normalize_with.and_then(Language::pack) else {
            return Cow::Borrowed(body);
        };
        let n = pack.normalize_body(body);
        if n.trim().is_empty() {
            Cow::Borrowed(body)
        } else {
            n
        }
    }

    /// `self`, or the default if the threshold is outside `0.0 < t <= 1.0`
    /// (NaN included).
    fn checked(self) -> Self {
        if self.rename_threshold > 0.0 && self.rename_threshold <= 1.0 {
            self
        } else {
            Self::default()
        }
    }
}

/// How one side changed an entity relative to base.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// Same text, same relative position.
    Unchanged,
    /// Text differs.
    Modified,
    /// Not in base; added on this side.
    Added,
    /// In base; removed on this side.
    Deleted,
    /// Same text, different position relative to the other entities.
    Moved,
    /// Matched by body similarity under a different name. The body may also
    /// differ slightly; compare the texts to know.
    Renamed { from: String },
    /// Neither in base nor on this side (the other side added it).
    Absent,
}

impl Change {
    /// Whether this side touched the entity at all.
    pub fn is_changed(&self) -> bool {
        !matches!(self, Change::Unchanged | Change::Absent)
    }
}

/// One side's view of a matched entity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Side {
    /// Index into this side's entity slice, if the side has the entity.
    pub index: Option<usize>,
    pub change: Change,
}

/// One entity matched across the three versions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityChange {
    pub kind: EntityKind,
    /// The entity's current name: ours if present, else theirs, else base.
    pub name: String,
    /// Index into the base entity slice, if base has the entity.
    pub base: Option<usize>,
    pub ours: Side,
    pub theirs: Side,
}

/// Match entities with the default [`MatchOptions`].
pub fn match_entities(
    base: &[Entity],
    ours: &[Entity],
    theirs: &[Entity],
    src: Sources,
) -> Vec<EntityChange> {
    match_entities_with(base, ours, theirs, src, &MatchOptions::default())
}

/// A matched entity before classification: indices into each version.
#[derive(Debug, Clone, Copy, Default)]
struct Group {
    base: Option<usize>,
    ours: Option<usize>,
    theirs: Option<usize>,
    ours_renamed: bool,
    theirs_renamed: bool,
}

/// Match entities across the three versions and classify each side's change.
pub fn match_entities_with(
    base: &[Entity],
    ours: &[Entity],
    theirs: &[Entity],
    src: Sources,
    opts: &MatchOptions,
) -> Vec<EntityChange> {
    match_entities_unless(base, ours, theirs, src, opts, false)
}

/// [`match_entities_with`]. With `unpair_empty`, a top-level class that a side
/// seems to have renamed and moved, and that has no members in base or on that
/// side, is one it deleted and another it added.
pub(crate) fn match_entities_unless(
    base: &[Entity],
    ours: &[Entity],
    theirs: &[Entity],
    src: Sources,
    opts: &MatchOptions,
    unpair_empty: bool,
) -> Vec<EntityChange> {
    let mut groups: Vec<Group> = (0..base.len())
        .map(|i| Group {
            base: Some(i),
            ..Group::default()
        })
        .collect();

    let base_keys = key_index(base);
    let rust = opts.normalize_with.is_some_and(|l| l.name() == "rust");
    let [ours_same, theirs_same] = if rust {
        renamed_lifetimes::pairs([base, ours, theirs], src)
    } else {
        Default::default()
    };
    let mut ours_group = match_side(
        &mut groups,
        base,
        ours,
        &base_keys,
        src.base,
        src.ours,
        opts,
        &ours_same,
        SideSel::Ours,
    );
    let mut theirs_group = match_side(
        &mut groups,
        base,
        theirs,
        &base_keys,
        src.base,
        src.theirs,
        opts,
        &theirs_same,
        SideSel::Theirs,
    );

    unpair_lookalike_classes(
        &mut groups,
        src,
        [base, ours, theirs],
        &mut ours_group,
        &mut theirs_group,
    );
    // A member renamed out of a container its side deleted, while the
    // other side changed that container.
    unpair_out_of_deleted(
        &mut groups,
        src,
        base,
        ours,
        theirs,
        &mut ours_group,
        &mut theirs_group,
    );
    pair_both_renamed(
        &mut groups,
        src,
        [base, ours, theirs],
        opts,
        &mut ours_group,
        &mut theirs_group,
    );
    if unpair_empty {
        unpair_empty_classes(&mut groups, base, ours, &mut ours_group, SideSel::Ours);
        unpair_empty_classes(
            &mut groups,
            base,
            theirs,
            &mut theirs_group,
            SideSel::Theirs,
        );
    }

    // Ours-only additions get their own group.
    let ours_group: Vec<usize> = ours_group
        .into_iter()
        .map(|g| {
            g.unwrap_or_else(|| {
                groups.push(Group::default());
                groups.len() - 1
            })
        })
        .collect();
    for (oi, &g) in ours_group.iter().enumerate() {
        if groups[g].base.is_none() {
            groups[g].ours = Some(oi);
        }
    }

    // Theirs additions: pair with an identical-key ours addition, else new.
    let added_ours: HashMap<(EntityKind, &str), usize> = ours_group
        .iter()
        .enumerate()
        .filter(|(_, &g)| groups[g].base.is_none())
        .map(|(oi, &g)| (ours[oi].key(), g))
        .collect();
    for (ti, slot) in theirs_group.iter_mut().enumerate() {
        if slot.is_some() {
            continue;
        }
        let g = match added_ours.get(&theirs[ti].key()) {
            Some(&g) if groups[g].theirs.is_none() => g,
            _ => {
                groups.push(Group::default());
                groups.len() - 1
            }
        };
        groups[g].theirs = Some(ti);
        *slot = Some(g);
    }
    // Every theirs entity now has exactly one group.
    let theirs_group: Vec<usize> = theirs_group.into_iter().flatten().collect();

    let ours_moved = moved_groups(&groups, &ours_group, base, ours, SideSel::Ours);
    let theirs_moved = moved_groups(&groups, &theirs_group, base, theirs, SideSel::Theirs);

    let order = layout(&groups, &ours_group, &theirs_group, base, ours, theirs);

    order
        .into_iter()
        .map(|g| {
            let grp = &groups[g];
            let (kind, name) = match (grp.ours, grp.theirs, grp.base) {
                (Some(i), _, _) => (ours[i].kind, ours[i].name.as_str()),
                (None, Some(i), _) => (theirs[i].kind, theirs[i].name.as_str()),
                (None, None, Some(i)) => (base[i].kind, base[i].name.as_str()),
                // Unreachable: every group holds at least one entity.
                (None, None, None) => (EntityKind::Interstitial, ""),
            };
            EntityChange {
                kind,
                name: name.to_owned(),
                base: grp.base,
                ours: Side {
                    index: grp.ours,
                    change: classify(
                        grp.base.map(|i| &base[i]),
                        grp.ours.map(|i| &ours[i]),
                        src.base,
                        src.ours,
                        grp.ours_renamed,
                        ours_moved[g],
                    ),
                },
                theirs: Side {
                    index: grp.theirs,
                    change: classify(
                        grp.base.map(|i| &base[i]),
                        grp.theirs.map(|i| &theirs[i]),
                        src.base,
                        src.theirs,
                        grp.theirs_renamed,
                        theirs_moved[g],
                    ),
                },
            }
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SideSel {
    Ours,
    Theirs,
}

impl Group {
    fn side(&self, s: SideSel) -> Option<usize> {
        match s {
            SideSel::Ours => self.ours,
            SideSel::Theirs => self.theirs,
        }
    }

    fn renamed(&self, s: SideSel) -> bool {
        match s {
            SideSel::Ours => self.ours_renamed,
            SideSel::Theirs => self.theirs_renamed,
        }
    }

    fn clear_side(&mut self, s: SideSel) {
        match s {
            SideSel::Ours => (self.ours, self.ours_renamed) = (None, false),
            SideSel::Theirs => (self.theirs, self.theirs_renamed) = (None, false),
        }
    }

    fn set_side(&mut self, s: SideSel, idx: usize, renamed: bool) {
        match s {
            SideSel::Ours => {
                self.ours = Some(idx);
                self.ours_renamed = renamed;
            }
            SideSel::Theirs => {
                self.theirs = Some(idx);
                self.theirs_renamed = renamed;
            }
        }
    }
}

/// Undo a rename out of a deleted container when the other side added
/// a member or edited the container or any member, including the moved
/// one (yonk-dnna, yonk-zi69). Similarity alone can pair unrelated short
/// bodies. Treat the destination as an addition so the original member
/// conflicts with the deletion in the same block as its parent.
fn unpair_out_of_deleted(
    groups: &mut [Group],
    src: Sources,
    base: &[Entity],
    ours: &[Entity],
    theirs: &[Entity],
    ours_group: &mut [Option<usize>],
    theirs_group: &mut [Option<usize>],
) {
    fn ancestors(name: &str) -> impl Iterator<Item = &str> {
        std::iter::successors(Some(name), |s| split_member(s).map(|(parent, _)| parent)).skip(1)
    }
    // Per side, the containers it lost that the other side changed,
    // all found before any rename is undone.
    let plans = [SideSel::Ours, SideSel::Theirs].map(|sel| {
        let mut changed: HashSet<&str> = HashSet::new();
        // Cheap test first: a rename on this side.
        if !groups.iter().any(|g| g.renamed(sel)) {
            return changed;
        }
        let (other, other_group, other_sel, other_src) = match sel {
            SideSel::Ours => (theirs, &*theirs_group, SideSel::Theirs, src.theirs),
            SideSel::Theirs => (ours, &*ours_group, SideSel::Ours, src.ours),
        };
        // Named base entities this side lost.
        let lost: HashSet<&str> = groups
            .iter()
            .filter(|g| g.side(sel).is_none())
            .filter_map(|g| base.get(g.base?))
            .filter(|e| is_named(e))
            .map(|e| e.name.as_str())
            .collect();
        if lost.is_empty() {
            return changed;
        }
        let added = other
            .iter()
            .zip(other_group)
            .filter(|(e, g)| g.is_none() && is_named(e));
        let edited = groups.iter().filter_map(|g| {
            let was = base.get(g.base?)?;
            let kept = other.get(g.side(other_sel)?)?;
            (is_named(was) && text(src.base, was) != text(other_src, kept))
                .then_some(was.name.as_str())
        });
        // Edits count at the container itself too. Additions count only
        // under an existing container.
        for name in edited {
            if lost.contains(name) {
                changed.insert(name);
            }
            changed.extend(ancestors(name).filter(|parent| lost.contains(parent)));
        }
        for (e, _) in added {
            changed.extend(ancestors(&e.name).filter(|parent| lost.contains(parent)));
        }
        changed
    });
    for (sel, changed) in [SideSel::Ours, SideSel::Theirs].into_iter().zip(plans) {
        if changed.is_empty() {
            continue;
        }
        let side_group = match sel {
            SideSel::Ours => &mut *ours_group,
            SideSel::Theirs => &mut *theirs_group,
        };
        for g in groups.iter_mut() {
            let was = g.base.and_then(|bi| base.get(bi));
            if !g.renamed(sel)
                || !was.is_some_and(|e| ancestors(&e.name).any(|parent| changed.contains(parent)))
            {
                continue;
            }
            if let Some(slot) = g.side(sel).and_then(|si| side_group.get_mut(si)) {
                *slot = None;
            }
            g.clear_side(sel);
        }
    }
}

/// Undo each rename of a top-level class that also moved it across an entity
/// its side kept, when the other side changed the class and nothing but its
/// shape says that it is the same one ([`keeps_own_line`]). Otherwise a class
/// deleted here and an unrelated one added elsewhere (`class Meta: pass` in
/// both) pass for a move, and the other side's change to the old class lands
/// in the new one. Apart, that change conflicts with the deletion.
///
/// Not when the other side renamed the class too: two names for it conflict
/// as they are, and with one pair undone that could come out clean.
///
/// Before [`unpair_out_of_deleted`], which then takes the members apart.
fn unpair_lookalike_classes(
    groups: &mut [Group],
    src: Sources,
    [base, ours, theirs]: [&[Entity]; 3],
    ours_group: &mut [Option<usize>],
    theirs_group: &mut [Option<usize>],
) {
    for sel in [SideSel::Ours, SideSel::Theirs] {
        let (side, side_src, other, other_src, other_group, other_sel) = match sel {
            SideSel::Ours => (
                ours,
                src.ours,
                theirs,
                src.theirs,
                &*theirs_group,
                SideSel::Theirs,
            ),
            SideSel::Theirs => (
                theirs,
                src.theirs,
                ours,
                src.ours,
                &*ours_group,
                SideSel::Ours,
            ),
        };
        let side_group = match sel {
            SideSel::Ours => &*ours_group,
            SideSel::Theirs => &*theirs_group,
        };
        // Another new class where the old one was is more likely the renamed
        // one: then the pair is a wrong guess, but the class isn't deleted.
        let replaced_in_place = |b: usize| {
            side.iter().zip(side_group).enumerate().any(|(i, (e, g))| {
                g.is_none()
                    && e.kind == EntityKind::Class
                    && !crosses_kept(groups, [b, i], [base, side], sel)
            })
        };
        let plan: Vec<(usize, usize)> = (0..groups.len())
            .filter_map(|g| {
                let (b, s) = (groups[g].base?, groups[g].side(sel)?);
                let o = groups[g].side(other_sel)?;
                // Cheap tests first: few classes are renamed and moved.
                (base[b].kind == EntityKind::Class
                    && !groups[g].renamed(other_sel)
                    && crossed_rename(groups, g, base, side, sel)
                    && crosses_kept(groups, [b, s], [base, side], sel)
                    && class_changed(
                        groups,
                        [b, o],
                        [base, other],
                        [src.base, other_src],
                        other_group,
                        other_sel,
                    )
                    && !replaced_in_place(b)
                    && !keeps_own_line([base, side], [b, s], [src.base, side_src]))
                .then_some((g, s))
            })
            .collect();
        let side_group = match sel {
            SideSel::Ours => &mut *ours_group,
            SideSel::Theirs => &mut *theirs_group,
        };
        for (g, s) in plan {
            groups[g].clear_side(sel);
            side_group[s] = None;
        }
    }
}

/// Whether `base[b]` and `side[s]` stand on different sides of an entity that
/// kept its name. A renamed one may be a wrong guess itself.
fn crosses_kept(
    groups: &[Group],
    [b, s]: [usize; 2],
    [base, side]: [&[Entity]; 2],
    sel: SideSel,
) -> bool {
    groups.iter().any(|g| {
        let (Some(b2), Some(s2)) = (g.base, g.side(sel)) else {
            return false;
        };
        !g.renamed(sel) && is_named(&base[b2]) && is_named(&side[s2]) && (b2 < b) != (s2 < s)
    })
}

/// Whether a side edited the class `base[b]`, its `side[s]`, or a member of
/// it, or added a member to it. Only deleting members doesn't count: nothing
/// of that is lost when the class goes.
fn class_changed(
    groups: &[Group],
    [b, s]: [usize; 2],
    [base, side]: [&[Entity]; 2],
    [base_src, side_src]: [&str; 2],
    side_group: &[Option<usize>],
    sel: SideSel,
) -> bool {
    // Deleting a member can leave a blank line less at the next one.
    fn code<'a>(src: &'a str, e: &Entity) -> impl Iterator<Item = &'a str> {
        text(src, e).lines().filter(|l| !l.trim().is_empty())
    }
    let edited = groups.iter().any(|g| {
        let (Some(was), Some(is)) = (g.base, g.side(sel)) else {
            return false;
        };
        is_named(&base[was])
            && in_class(&base[was], &base[b])
            && !code(base_src, &base[was]).eq(code(side_src, &side[is]))
    });
    edited
        || side
            .iter()
            .zip(side_group)
            .any(|(e, g)| g.is_none() && is_named(e) && in_class(e, &side[s]))
}

/// Whether `e` is the class itself or one of its members, at any depth.
fn in_class(e: &Entity, class: &Entity) -> bool {
    e.name
        .strip_prefix(class.name.as_str())
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

/// Whether the class `side[s]` has a line of code of `base[b]` that stands
/// nowhere else in base. The header of the class or of a member is none, as
/// any two can share one, and neither is an empty body.
fn keeps_own_line(
    [base, side]: [&[Entity]; 2],
    [b, s]: [usize; 2],
    [base_src, side_src]: [&str; 2],
) -> bool {
    fn lines<'a>(src: &'a str, e: &Entity) -> impl Iterator<Item = &'a str> {
        text(src, e).lines().map(str::trim)
    }
    // The code lines of a class, each member's header left out.
    let own = |units: &[Entity], class: &Entity, src| {
        let mut out = HashSet::new();
        for e in units.iter().filter(|e| is_named(e) && in_class(e, class)) {
            let name = identifier(&e.name);
            let body = text(src, e).trim().contains('\n');
            let header = lines(src, e)
                .position(|l| l.contains(name))
                .filter(|_| body || e.name == class.name);
            let code = lines(src, e)
                .enumerate()
                .filter(|&(i, _)| Some(i) != header);
            out.extend(code.map(|(_, l)| l).filter(|l| {
                l.contains(|c: char| c.is_alphanumeric()) && !matches!(*l, "pass" | "pass;")
            }));
        }
        out
    };
    let mut kept = own(base, &base[b], base_src);
    let now = own(side, &side[s], side_src);
    kept.retain(|l| now.contains(l));
    for e in base.iter().filter(|e| !in_class(e, &base[b])) {
        if kept.is_empty() {
            break;
        }
        for l in lines(base_src, e) {
            kept.remove(l);
        }
    }
    !kept.is_empty()
}

/// Undo each rename of a top-level class that also moved it across an entity
/// its side kept, when it has no members in base or on that side. The other
/// may have some: a class is matched by its header alone.
fn unpair_empty_classes(
    groups: &mut [Group],
    base: &[Entity],
    side: &[Entity],
    side_group: &mut [Option<usize>],
    sel: SideSel,
) {
    let plan: Vec<(usize, usize)> = (0..groups.len())
        .filter_map(|g| {
            let (b, s) = (groups[g].base?, groups[g].side(sel)?);
            (base[b].kind == EntityKind::Class
                && !(has_members(base, b) && has_members(side, s))
                && crossed_rename(groups, g, base, side, sel))
            .then_some((g, s))
        })
        .collect();
    for (g, s) in plan {
        groups[g].clear_side(sel);
        side_group[s] = None;
    }
}

/// Pair a function or method that both sides replaced in place, each under a
/// new name of its own, with both replacements. Each may score below the
/// rename threshold, as when a short test is renamed and its assertions
/// rewritten. Read as a delete on both sides plus two additions, the merge
/// would keep both rewrites of one method, where git conflicts.
///
/// The place is evidence that a single rename lacks, so half of what sets the
/// method apart from the rest of the file is enough ([`kept_words`]). Two
/// unrelated methods added where both sides deleted one stay additions, also
/// when they share the header and `return x;` that every function there has.
fn pair_both_renamed(
    groups: &mut [Group],
    src: Sources,
    [base, ours, theirs]: [&[Entity]; 3],
    opts: &MatchOptions,
    ours_group: &mut [Option<usize>],
    theirs_group: &mut [Option<usize>],
) {
    let callable = |e: &Entity| matches!(e.kind, EntityKind::Function | EntityKind::Method);
    let lost: Vec<usize> = (0..base.len())
        .filter(|&bi| {
            groups[bi].ours.is_none() && groups[bi].theirs.is_none() && callable(&base[bi])
        })
        .collect();
    if lost.is_empty() {
        return;
    }
    // A name both sides added is one addition (see the caller).
    let added = |side: &[Entity], group: &[Option<usize>], other: &[Entity]| -> Vec<usize> {
        let taken: HashSet<_> = other.iter().map(Entity::key).collect();
        (0..side.len())
            .filter(|&i| {
                group[i].is_none() && callable(&side[i]) && !taken.contains(&side[i].key())
            })
            .collect()
    };
    let added_ours = added(ours, ours_group, theirs);
    let added_theirs = added(theirs, theirs_group, ours);
    if added_ours.is_empty() || added_theirs.is_empty() {
        return;
    }
    let code = |from: &str, e: &Entity| {
        let body = normalize(&opts.normalize_body(text(from, e)), &e.name);
        let body = normalize_test_call(body, &e.name);
        match body.split_once('\u{0}') {
            Some((_, after)) => after.to_owned(),
            None => body,
        }
    };
    // Counted for the first addition in place of a lost method, if any.
    let word_uses = OnceCell::new();
    // The additions of one side that stand where it lost `bi`, with how much
    // of its code they kept.
    let replacements = |bi: usize, was: &str, sel: SideSel| -> Vec<(f64, usize)> {
        let (side, from, added) = match sel {
            SideSel::Ours => (ours, src.ours, &added_ours),
            SideSel::Theirs => (theirs, src.theirs, &added_theirs),
        };
        // The nearest named entities around `bi` that the side still has.
        let kept = |i: usize| groups[i].side(sel).filter(|_| is_named(&base[i]));
        let after = (0..bi).rev().find_map(kept);
        let before = (bi + 1..base.len()).find_map(kept);
        // Whether most of the base's other functions have a word of `was` too.
        let usual = |word: &str| {
            let (functions, uses) = word_uses.get_or_init(|| {
                let mut functions = 0;
                let mut uses: HashMap<String, usize> = HashMap::new();
                for e in base.iter().filter(|e| callable(e)) {
                    functions += 1;
                    let code = code(src.base, e);
                    for word in words(&code).into_iter().collect::<HashSet<_>>() {
                        *uses.entry(word.to_owned()).or_default() += 1;
                    }
                }
                (functions, uses)
            });
            // Neither count includes the lost method itself.
            let others = uses.get(word).map_or(0, |n| n - 1);
            2 * others > functions - 1
        };
        added
            .iter()
            .copied()
            .filter(|&si| {
                after.map_or(true, |a| a < si)
                    && before.map_or(true, |b| si < b)
                    && side[si].kind == base[bi].kind
                    && same_container(groups, base, side, bi, si, sel)
                    && !has_members(side, si)
            })
            .map(|si| (kept_words(was, &code(from, &side[si]), &usual), si))
            .filter(|&(score, _)| score >= REPLACED_THRESHOLD)
            .collect()
    };
    let mut found: Vec<(f64, usize, usize, usize)> = Vec::new();
    for bi in lost {
        if has_members(base, bi) {
            continue;
        }
        let was = code(src.base, &base[bi]);
        let by_ours = replacements(bi, &was, SideSel::Ours);
        if by_ours.is_empty() {
            continue;
        }
        for (t_score, ti) in replacements(bi, &was, SideSel::Theirs) {
            for &(o_score, oi) in &by_ours {
                found.push((o_score + t_score, bi, oi, ti));
            }
        }
    }
    // Best score first; ties in source order so the result is deterministic.
    found.sort_by(|x, y| {
        y.0.total_cmp(&x.0)
            .then((x.1, x.2, x.3).cmp(&(y.1, y.2, y.3)))
    });
    for (_, bi, oi, ti) in found {
        if groups[bi].ours.is_none() && ours_group[oi].is_none() && theirs_group[ti].is_none() {
            groups[bi].set_side(SideSel::Ours, oi, true);
            groups[bi].set_side(SideSel::Theirs, ti, true);
            ours_group[oi] = Some(bi);
            theirs_group[ti] = Some(bi);
        }
    }
}

/// Share of a method's own words that must survive on each side for two
/// different methods in its place to be its renames (see [`kept_words`]).
const REPLACED_THRESHOLD: f64 = 0.5;

/// How many different words of its own a replacement must keep. In a file with
/// few other functions nothing tells boilerplate (`const`, `return`, a type)
/// from the rest, and a few such words say nothing.
const REPLACED_MIN_WORDS: usize = 5;

/// Whether `base[bi]` and `side[si]` stand in the same container, which the
/// side may have renamed.
fn same_container(
    groups: &[Group],
    base: &[Entity],
    side: &[Entity],
    bi: usize,
    si: usize,
    sel: SideSel,
) -> bool {
    fn container(e: &Entity) -> &str {
        e.name.rfind(['.', '/']).map_or("", |at| &e.name[..at])
    }
    let (was, is) = (container(&base[bi]), container(&side[si]));
    was == is
        || base
            .iter()
            .zip(groups)
            .filter(|(e, _)| is_named(e) && e.name == was)
            .filter_map(|(_, g)| side.get(g.side(sel)?))
            .any(|e| e.name == is)
}

/// Whether other entities are members of `entities[i]` (a nested suite).
pub(crate) fn has_members(entities: &[Entity], i: usize) -> bool {
    let name = entities[i].name.as_str();
    entities.iter().any(|e| {
        e.name
            .strip_prefix(name)
            .is_some_and(|rest| rest.starts_with('.'))
    })
}

/// The words of a piece of code, in order.
fn words(code: &str) -> Vec<&str> {
    code.split(|c: char| !c.is_alphanumeric() && c != '_' && c != '$')
        .filter(|w| !w.is_empty())
        .collect()
}

/// Share of the method's own words in `was` that `is` still has, in order. Its
/// own are those that are not `usual`, in most of the file's other functions
/// too: what two functions of one file have in common anyway is no evidence.
/// By word, so a short method that changed a value on every line still counts
/// as kept, and of `was` alone, so a rewrite may add as much as it likes. Long
/// code, where words are slow and lines say enough, is compared by the lines
/// that have a word of its own. 0.0 below [`REPLACED_MIN_WORDS`].
fn kept_words(was: &str, is: &str, usual: &dyn Fn(&str) -> bool) -> f64 {
    const MAX_WORDS: usize = 1000;
    let mut a = words(was);
    a.retain(|w| !usual(w));
    let own: HashSet<&str> = a.iter().copied().collect();
    let mut b = words(is);
    b.retain(|w| own.contains(w));
    if b.iter().collect::<HashSet<_>>().len() < REPLACED_MIN_WORDS {
        return 0.0;
    }
    if a.len().max(b.len()) > MAX_WORDS {
        let lines = |code| -> Vec<&str> {
            str::lines(code)
                .map(str::trim)
                .filter(|l| words(l).iter().any(|w| own.contains(w)))
                .collect()
        };
        (a, b) = (lines(was), lines(is));
    }
    lcs_len(&a, &b) as f64 / a.len() as f64
}

/// First index of each key. Parsed files have unique keys; with duplicates
/// the later ones stay unmatched by key.
fn key_index(entities: &[Entity]) -> HashMap<(EntityKind, &str), usize> {
    let mut map = HashMap::with_capacity(entities.len());
    for (i, e) in entities.iter().enumerate() {
        map.entry(e.key()).or_insert(i);
    }
    map
}

/// Match one side's entities to base groups by key, then as `same` (base and
/// side index) pairs them, then by rename similarity. Returns, per side entity, the base group it joined.
#[allow(clippy::too_many_arguments)]
fn match_side(
    groups: &mut [Group],
    base: &[Entity],
    side: &[Entity],
    base_keys: &HashMap<(EntityKind, &str), usize>,
    base_src: &str,
    side_src: &str,
    opts: &MatchOptions,
    same: &[(usize, usize)],
    sel: SideSel,
) -> Vec<Option<usize>> {
    let mut out = vec![None; side.len()];
    for (si, e) in side.iter().enumerate() {
        if let Some(&bi) = base_keys.get(&e.key()) {
            if groups[bi].side(sel).is_none() {
                groups[bi].set_side(sel, si, false);
                out[si] = Some(bi);
            }
        }
    }

    for &(bi, si) in same {
        if groups[bi].side(sel).is_none() && out[si].is_none() {
            groups[bi].set_side(sel, si, true);
            out[si] = Some(bi);
        }
    }

    // Rename candidates: named, unmatched entities of the same kind.
    let free_base: Vec<usize> = (0..base.len())
        .filter(|&bi| groups[bi].side(sel).is_none() && is_named(&base[bi]))
        .collect();
    let free_side: Vec<usize> = (0..side.len())
        .filter(|&si| out[si].is_none() && is_named(&side[si]))
        .collect();
    if free_base.is_empty() || free_side.is_empty() {
        return out;
    }
    // Each candidate's text, as written and with its own name replaced.
    let texts = |src: &str, e: &Entity| -> (String, String) {
        let body = opts.normalize_body(text(src, e));
        let norm = normalize(&body, &e.name);
        let norm = match e.kind {
            EntityKind::Class | EntityKind::Method => normalize_test_call(norm, &e.name),
            _ => norm,
        };
        (body.into_owned(), norm)
    };
    let base_texts: Vec<_> = free_base
        .iter()
        .map(|&bi| texts(base_src, &base[bi]))
        .collect();
    let side_texts: Vec<_> = free_side
        .iter()
        .map(|&si| texts(side_src, &side[si]))
        .collect();
    let mut pairs: Vec<(f64, usize, usize)> = Vec::new();
    for (a, &bi) in free_base.iter().enumerate() {
        for (b, &si) in free_side.iter().enumerate() {
            if base[bi].kind != side[si].kind {
                continue;
            }
            let ((was, was_norm), (is, is_norm)) = (&base_texts[a], &side_texts[b]);
            let mut score = similarity(was_norm, is_norm, opts.rename_threshold);
            if score < opts.rename_threshold {
                score =
                    similarity_as_written([was, was_norm], [is, is_norm], opts.rename_threshold);
            }
            if score < opts.rename_threshold && rescoped(&base[bi], &side[si]) {
                score = similarity(
                    &definition(was_norm),
                    &definition(is_norm),
                    opts.rename_threshold,
                );
            }
            if score >= opts.rename_threshold {
                pairs.push((score, bi, si));
            }
        }
    }
    // Best score first; ties in source order so the result is deterministic.
    pairs.sort_by(|x, y| y.0.total_cmp(&x.0).then(x.1.cmp(&y.1)).then(x.2.cmp(&y.2)));
    let mut renamed: Vec<(usize, usize)> = Vec::new();
    for (_, bi, si) in pairs {
        if groups[bi].side(sel).is_none() && out[si].is_none() {
            groups[bi].set_side(sel, si, true);
            out[si] = Some(bi);
            // A class, or a member that may hold members (a nested suite).
            if matches!(base[bi].kind, EntityKind::Class | EntityKind::Method) {
                renamed.push((bi, si));
            }
        }
    }
    follow_renamed_classes(
        groups, base, side, base_src, side_src, opts, &mut out, renamed, sel,
    );
    out
}

/// Members of a class (or test suite) matched as a rename: base
/// `Old.member` and side `New.member` are the same member when their
/// bodies still share most of their code, even below the rename threshold.
/// Without this a suite renamed together with a heavily edited case reads
/// as the old case deleted and a new one added, and the other side's
/// changes to the old suite land next to nothing (express db4a061
/// `test/app.js`: `describe('app.route')` became
/// `describe('app.mountpath')` and its one case changed three of its
/// lines).
///
/// A suite's header is one line, so any two suites score as a rename; the
/// member's own code is the evidence. Its header line (the name, which the
/// rename placeholder stands for) and its closer-only lines (`})`) are left
/// out, and at least [`FOLLOW_THRESHOLD`] of what remains must match. A
/// suite deleted while an unrelated one with a same-named case was added
/// (`it('t')` in both) shares none of that and stays a delete plus an add.
///
/// Only entities still unmatched on both ends pair, by exact key once the
/// class prefix is swapped, so a member the side kept or renamed elsewhere
/// is never taken. Nested suites (members that hold members) follow too:
/// every pair made here passes its own prefix on, and so does a member
/// renamed by similarity, so a suite renamed inside a renamed suite still
/// brings its cases.
#[allow(clippy::too_many_arguments)]
fn follow_renamed_classes(
    groups: &mut [Group],
    base: &[Entity],
    side: &[Entity],
    base_src: &str,
    side_src: &str,
    opts: &MatchOptions,
    out: &mut [Option<usize>],
    mut queue: Vec<(usize, usize)>,
    sel: SideSel,
) {
    if queue.is_empty() {
        return;
    }
    // First index of each key, as `key_index` keeps it.
    let mut free_side: HashMap<(EntityKind, &str), usize> = HashMap::new();
    for (si, e) in side.iter().enumerate() {
        if out[si].is_none() && is_named(e) {
            free_side.entry(e.key()).or_insert(si);
        }
    }
    let threshold = FOLLOW_THRESHOLD.min(opts.rename_threshold);
    while let Some((pb, ps)) = queue.pop() {
        let (old, new) = (base[pb].name.as_str(), side[ps].name.as_str());
        for (bi, e) in base.iter().enumerate() {
            if groups[bi].side(sel).is_some() || !is_named(e) {
                continue;
            }
            let Some(rest) = e.name.strip_prefix(old).filter(|r| r.starts_with('.')) else {
                continue;
            };
            let name = format!("{new}{rest}");
            let Some(&si) = free_side.get(&(e.kind, name.as_str())) else {
                continue;
            };
            if out[si].is_some() {
                continue;
            }
            let own = |src: &str, ent: &Entity| {
                let body = normalize(&opts.normalize_body(text(src, ent)), &ent.name);
                own_code(&normalize_test_call(body, &ent.name))
            };
            let (b, s) = (own(base_src, e), own(side_src, &side[si]));
            // A member that is all header and closers carries no evidence.
            if b.is_empty() || s.is_empty() {
                continue;
            }
            if similarity(&b, &s, threshold) < threshold {
                continue;
            }
            groups[bi].set_side(sel, si, true);
            out[si] = Some(bi);
            queue.push((bi, si));
        }
    }
}

/// Share of a renamed class's member's own code that must survive for the
/// member to follow the class (see [`follow_renamed_classes`]).
const FOLLOW_THRESHOLD: f64 = 0.5;

/// A normalised body without the lines that say nothing about the code: the
/// line holding the rename placeholder (the header) and lines of closing
/// punctuation only (`})`, `});`, `}`).
fn own_code(unit: &str) -> String {
    let mut out = String::with_capacity(unit.len());
    for line in unit.lines() {
        let t = line.trim();
        if t.is_empty() || t.contains('\u{0}') || t.bytes().all(|b| b"})];,".contains(&b)) {
            continue;
        }
        out.push_str(t);
        out.push('\n');
    }
    out
}

/// Whether `side` may be `base` moved into or out of a top-level block
/// (`if (DEBUG) {`, `if TYPE_CHECKING:`): a function, class or method with
/// the same identifier in another block scope (`f` and `if (DEBUG)/f`).
fn rescoped(base: &Entity, side: &Entity) -> bool {
    let definition = |e: &Entity| {
        matches!(
            e.kind,
            EntityKind::Function | EntityKind::Class | EntityKind::Method
        )
    };
    fn scope(e: &Entity) -> Option<&str> {
        e.name.rsplit_once(BLOCK_SEP).map(|(b, _)| b)
    }
    definition(base)
        && definition(side)
        && identifier(&base.name) == identifier(&side.name)
        && scope(base) != scope(side)
}

/// A normalised unit (see [`normalize`]) from its header on (the first
/// line naming the entity): the block opener folded in front of a wrapped
/// definition is dropped, and so is an `export ` (or `export default `)
/// prefix, which a TS function moved into a block must lose. Without this
/// a short function scores below the rename threshold on those two lines
/// alone, and its wrap reads as a delete and an add.
fn definition(unit: &str) -> String {
    let mut out = String::with_capacity(unit.len());
    let mut seen = false;
    for line in unit.lines() {
        seen |= line.contains('\u{0}');
        if !seen {
            continue;
        }
        let code = line.trim_start();
        let code = code
            .strip_prefix("export default ")
            .or_else(|| code.strip_prefix("export "))
            .unwrap_or(code);
        out.push_str(code);
        out.push('\n');
    }
    out
}

fn is_named(e: &Entity) -> bool {
    e.kind != EntityKind::Interstitial
}

/// The text of `e` in `src`, or "" if the span doesn't fit (mismatched input).
fn text<'a>(src: &'a str, e: &Entity) -> &'a str {
    src.get(e.span.clone()).unwrap_or("")
}

/// The bare identifier of an entity name: `Class.method#2` -> `method`.
/// Only a trailing `#n` (digits) is the parser's duplicate-key suffix; a `#`
/// that starts the last segment is a JS/TS private name and is kept:
/// `C.#x#2` -> `#x`. A definition nested in a top-level block drops the
/// block's label too: `if not t.TYPE_CHECKING/f` -> `f`.
fn identifier(name: &str) -> &str {
    let name = match name.rsplit_once('#') {
        Some((head, n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => head,
        _ => name,
    };
    name.rsplit(['.', '/']).next().unwrap_or(name)
}

/// `body` with the head of the test call a suite or case is keyed by (the
/// ECMAScript pack's `describe('%2Esend()')`: `describe('.send()'`, in any
/// quotes) replaced by the rename placeholder, as [`normalize`] does for an
/// identifier: a suite's header is one line, and renaming the suite (its
/// string) must not read as a delete and an add. Unchanged when the name is
/// not such a key or the head is not in `body`.
fn normalize_test_call(body: String, name: &str) -> String {
    let ident = identifier(name);
    let Some((callee, rest)) = ident.split_once("('") else {
        return body;
    };
    let Some(lit) = rest.strip_suffix("')") else {
        return body;
    };
    if callee.is_empty() || !callee.bytes().all(|b| is_ident_byte(b) || b == b'%') {
        return body;
    }
    let callee = crate::parse::unescape_key(callee);
    let lit = crate::parse::unescape_key(lit);
    for q in ['\'', '"', '`'] {
        let head = format!("{callee}({q}{lit}{q}");
        if let Some(pos) = body.find(&head) {
            let before_ok = body[..pos]
                .bytes()
                .next_back()
                .map_or(true, |b| !is_ident_byte(b) && b != b'.');
            if before_ok {
                let mut out = String::with_capacity(body.len());
                out.push_str(&body[..pos]);
                out.push('\u{0}');
                out.push_str(&body[pos + head.len()..]);
                return out;
            }
        }
    }
    body
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}

/// `body` with whole-word occurrences of the entity's identifier replaced by
/// a placeholder, so a rename alone doesn't lower similarity.
fn normalize(body: &str, name: &str) -> String {
    let ident = identifier(name);
    if ident.is_empty() {
        return body.to_owned();
    }
    let bytes = body.as_bytes();
    let mut out = String::with_capacity(body.len());
    let mut last = 0;
    for (pos, _) in body.match_indices(ident) {
        let end = pos + ident.len();
        let before_ok = pos == 0 || !is_ident_byte(bytes[pos - 1]);
        let after_ok = end == bytes.len() || !is_ident_byte(bytes[end]);
        if before_ok && after_ok && pos >= last {
            out.push_str(&body[last..pos]);
            out.push('\u{0}');
            last = end;
        }
    }
    out.push_str(&body[last..]);
    out
}

/// Line-based similarity in `0.0..=1.0`: `2 * LCS / (lines_a + lines_b)`,
/// ignoring leading/trailing whitespace and blank lines. Returns 0.0 early
/// when the line counts alone rule out reaching `threshold`.
pub(crate) fn similarity(a: &str, b: &str, threshold: f64) -> f64 {
    if a == b {
        return 1.0;
    }
    let la: Vec<&str> = a.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let lb: Vec<&str> = b.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let total = la.len() + lb.len();
    if total == 0 {
        return 1.0;
    }
    let best = 2.0 * la.len().min(lb.len()) as f64 / total as f64;
    if best < threshold {
        return 0.0;
    }
    2.0 * lcs_len(&la, &lb) as f64 / total as f64
}

/// [`similarity`] of two entities, each given as written and normalised (see
/// [`normalize`]), where a line that is the same as written counts too. A
/// rename may leave the old name in a line (`/** A. */` above what is now
/// `class B`): normalising replaces it on the old side only, so the line
/// nobody touched would read as edited. Returns 0.0 when no line could differ
/// that way, or the two forms don't line up.
fn similarity_as_written(a: [&str; 2], b: [&str; 2], threshold: f64) -> f64 {
    fn lines([raw, norm]: [&str; 2]) -> Option<Vec<(&str, &str)>> {
        // A test's title can span lines, which its placeholder doesn't.
        (raw.lines().count() == norm.lines().count()).then(|| {
            raw.lines()
                .zip(norm.lines())
                .map(|(raw, norm)| (raw.trim(), norm.trim()))
                .filter(|(raw, _)| !raw.is_empty())
                .collect()
        })
    }
    if a[0] == a[1] && b[0] == b[1] {
        return 0.0;
    }
    let (Some(a), Some(b)) = (lines(a), lines(b)) else {
        return 0.0;
    };
    let total = a.len() + b.len();
    if total == 0 || 2.0 * a.len().min(b.len()) as f64 / (total as f64) < threshold {
        return 0.0;
    }
    let same = |x: &(&str, &str), y: &(&str, &str)| x.0 == y.0 || x.1 == y.1;
    2.0 * lcs_len_by(&a, &b, same) as f64 / total as f64
}

/// Longest common subsequence length.
fn lcs_len(a: &[&str], b: &[&str]) -> usize {
    lcs_len_by(a, b, |x, y| x == y)
}

/// [`lcs_len`] with `same` as equality, O(n*m) time and O(m) memory.
fn lcs_len_by<T>(a: &[T], b: &[T], same: impl Fn(&T, &T) -> bool) -> usize {
    let mut prev = vec![0usize; b.len() + 1];
    let mut cur = vec![0usize; b.len() + 1];
    for x in a {
        for (j, y) in b.iter().enumerate() {
            cur[j + 1] = if same(x, y) {
                prev[j] + 1
            } else {
                prev[j + 1].max(cur[j])
            };
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

/// Per group: whether the side moved it. Among named entities present in
/// both base and the side, those outside a longest increasing run of base
/// positions (taken in side order) changed relative position.
fn moved_groups(
    groups: &[Group],
    side_group: &[usize],
    base: &[Entity],
    side: &[Entity],
    sel: SideSel,
) -> Vec<bool> {
    let mut moved = vec![false; groups.len()];
    // (group, base index) in side order.
    let seq: Vec<(usize, usize)> = side_group
        .iter()
        .enumerate()
        .filter(|(si, _)| is_named(&side[*si]))
        .filter_map(|(_, &g)| {
            let bi = groups[g].base?;
            (groups[g].side(sel).is_some() && is_named(&base[bi])).then_some((g, bi))
        })
        .collect();
    let keep = longest_increasing(&seq.iter().map(|&(_, bi)| bi).collect::<Vec<_>>());
    for (k, &(g, _)) in seq.iter().enumerate() {
        if !keep[k] {
            moved[g] = true;
        }
    }
    moved
}

/// Marks the elements of one longest strictly increasing subsequence.
/// Patience sorting, O(n log n).
fn longest_increasing(xs: &[usize]) -> Vec<bool> {
    let mut tails: Vec<usize> = Vec::new(); // indices into xs
    let mut parent: Vec<Option<usize>> = vec![None; xs.len()];
    for (i, &x) in xs.iter().enumerate() {
        let pos = tails.partition_point(|&t| xs[t] < x);
        parent[i] = pos.checked_sub(1).map(|p| tails[p]);
        if pos == tails.len() {
            tails.push(i);
        } else {
            tails[pos] = i;
        }
    }
    let mut keep = vec![false; xs.len()];
    let mut cur = tails.last().copied();
    while let Some(i) = cur {
        keep[i] = true;
        cur = parent[i];
    }
    keep
}

/// Output order: the ours layout, with every group ours lacks inserted after
/// its nearest preceding anchor (theirs order first, then base order).
///
/// A run of theirs' additions (up to the next entity ours has) that starts at
/// the top level skips anchors that are a [`crossed_rename`]. The run stays
/// together, so a class keeps its members and a comment the definition under it.
fn layout(
    groups: &[Group],
    ours_group: &[usize],
    theirs_group: &[usize],
    base: &[Entity],
    ours: &[Entity],
    theirs: &[Entity],
) -> Vec<usize> {
    // Position in ours of each group ours has.
    let mut ours_pos: Vec<Option<usize>> = vec![None; groups.len()];
    for (oi, &g) in ours_group.iter().enumerate() {
        ours_pos[g] = Some(oi);
    }
    // after[0] holds groups placed before every ours entity; after[k + 1]
    // holds groups placed after ours entity k.
    let mut after: Vec<Vec<usize>> = vec![Vec::new(); ours_group.len() + 1];
    let mut placed = vec![false; groups.len()];
    let mut anchor = 0;
    // The last anchor that is not a crossed rename, and the slot the current
    // run of additions goes to.
    let mut kept = 0;
    let mut run: Option<usize> = None;
    for (ti, &g) in theirs_group.iter().enumerate() {
        if let Some(p) = ours_pos[g] {
            anchor = p + 1;
            // Classes, types and members count as kept: a neighbouring unit
            // can hold their closer.
            let apart = matches!(ours[p].kind, EntityKind::Function | EntityKind::Constant);
            if !(apart && crossed_rename(groups, g, base, ours, SideSel::Ours)) {
                kept = anchor;
            }
            run = None;
            continue;
        }
        let slot = if groups[g].base.is_some() {
            anchor
        } else {
            *run.get_or_insert_with(|| {
                if theirs.get(ti).is_some_and(is_top_level) {
                    kept
                } else {
                    anchor
                }
            })
        };
        after[slot].push(g);
        placed[g] = true;
    }
    // Base groups that neither ours nor theirs placed: deleted on both
    // sides, or deleted by ours with theirs not reaching here.
    let mut anchor = 0;
    for g in 0..base.len() {
        match ours_pos[g] {
            Some(p) => anchor = p + 1,
            None if !placed[g] => after[anchor].push(g),
            None => {}
        }
    }
    let mut order = Vec::with_capacity(groups.len());
    order.append(&mut after[0]);
    for (oi, &g) in ours_group.iter().enumerate() {
        order.push(g);
        order.append(&mut after[oi + 1]);
    }
    order
}

/// Whether a side renamed the top-level entity `g` and put it on the other
/// side of an entity it shares with base. Its old neighbours are then no
/// longer next to it.
fn crossed_rename(
    groups: &[Group],
    g: usize,
    base: &[Entity],
    side: &[Entity],
    sel: SideSel,
) -> bool {
    // The named entity of a group, as its positions in base and the side.
    let at = |g: &Group| {
        let (b, s) = (g.base?, g.side(sel)?);
        (is_named(base.get(b)?) && is_named(side.get(s)?)).then_some((b, s))
    };
    if !groups[g].renamed(sel) {
        return false;
    }
    let Some((b, s)) = at(&groups[g]) else {
        return false;
    };
    !base[b].name.contains(BLOCK_SEP)
        && !side[s].name.contains(BLOCK_SEP)
        && groups
            .iter()
            .filter_map(at)
            .any(|(b2, s2)| b2 != b && (b2 < b) != (s2 < s))
}

/// Whether an added entity stands on its own at the top level of the file: a
/// section comment, or a definition that is no member and in no block.
fn is_top_level(e: &Entity) -> bool {
    match e.kind {
        EntityKind::Interstitial => e.name.starts_with(COMMENT),
        EntityKind::Method => false,
        _ => !e.name.contains(BLOCK_SEP),
    }
}

/// Classify one side's change to a matched entity.
fn classify(
    base: Option<&Entity>,
    side: Option<&Entity>,
    base_src: &str,
    side_src: &str,
    renamed: bool,
    moved: bool,
) -> Change {
    match (base, side) {
        (None, None) => Change::Absent,
        (None, Some(_)) => Change::Added,
        (Some(_), None) => Change::Deleted,
        (Some(b), Some(_)) if renamed => Change::Renamed {
            from: b.name.clone(),
        },
        (Some(b), Some(s)) => {
            if text(base_src, b) != text(side_src, s) {
                Change::Modified
            } else if moved {
                Change::Moved
            } else {
                Change::Unchanged
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::parse_entities;
    use crate::Language;

    fn run(lang: Language, base: &str, ours: &str, theirs: &str) -> Vec<EntityChange> {
        let parse = |s| parse_entities(lang, s).unwrap_or_else(|e| panic!("{lang:?}: {e}"));
        let (b, o, t) = (parse(base), parse(ours), parse(theirs));
        let out = match_entities(&b, &o, &t, Sources { base, ours, theirs });
        // Every entity of every version appears exactly once.
        for (len, pick) in [(b.len(), 0usize), (o.len(), 1usize), (t.len(), 2usize)] {
            let mut seen: Vec<usize> = out
                .iter()
                .filter_map(|c| match pick {
                    0 => c.base,
                    1 => c.ours.index,
                    _ => c.theirs.index,
                })
                .collect();
            seen.sort_unstable();
            assert_eq!(seen, (0..len).collect::<Vec<_>>(), "version {pick}");
        }
        out
    }

    #[test]
    fn a_short_function_wrapped_in_a_block_is_a_rename() {
        // `export` dropped by the wrap, and the block opener folded in front:
        // on a three-line function those two lines alone used to score
        // below the threshold (bead yonk-47h7).
        let base =
            "export function f(x: number): number {\n  return x + 1;\n}\n\nfunction g() {}\n";
        let wrapped = "if (DEBUG) {\n  function f(x: number): number {\n    return x + 1;\n  }\n}\n\nfunction g() {}\n";
        let defaulted = base.replace("export ", "export default ");
        for (lang, base, side) in [
            (Language::TypeScript, base, wrapped),
            (Language::TypeScript, defaulted.as_str(), wrapped),
            // Unwrapped, regaining `export`.
            (Language::TypeScript, wrapped, base),
        ] {
            let out = match_entities_with(
                &parse_entities(lang, base).unwrap(),
                &parse_entities(lang, side).unwrap(),
                &parse_entities(lang, base).unwrap(),
                Sources {
                    base,
                    ours: side,
                    theirs: base,
                },
                &MatchOptions::for_language(lang),
            );
            let f = out
                .iter()
                .find(|c| c.kind == EntityKind::Function && identifier(&c.name) == "f")
                .expect("f");
            assert!(
                matches!(f.ours.change, Change::Renamed { .. }),
                "{side}: {out:#?}"
            );
        }
        // Not a rename: another identifier, or the same scope.
        let e = |kind, name: &str| Entity {
            kind,
            name: name.into(),
            span: 0..0,
        };
        assert!(rescoped(
            &e(EntityKind::Function, "f"),
            &e(EntityKind::Function, "if (DEBUG)/f")
        ));
        assert!(rescoped(
            &e(EntityKind::Method, "if X/C.m"),
            &e(EntityKind::Method, "C.m")
        ));
        assert!(!rescoped(
            &e(EntityKind::Function, "f"),
            &e(EntityKind::Function, "if (DEBUG)/g")
        ));
        assert!(!rescoped(
            &e(EntityKind::Function, "if A/f"),
            &e(EntityKind::Function, "if A/f")
        ));
        assert!(!rescoped(
            &e(EntityKind::Constant, "f"),
            &e(EntityKind::Constant, "if A/f")
        ));
        assert_eq!(
            definition("if (X) {\n  export default function \u{0}() {\n    return 1;\n  }\n"),
            "function \u{0}() {\nreturn 1;\n}\n"
        );
    }

    #[test]
    fn rename_out_of_a_deleted_class_is_undone_only_when_the_other_side_changed_it() {
        let base = "\
class A:
    def a(self):
        return 0


class C:
    def f(self):
        return compute(1, 2)

    def h(self):
        return 4
";
        let deleter = "\
class A:
    def a(self):
        return 0

    def g(self):
        return compute(1, 2)
";
        let edited = base.replace("compute(1, 2)", "compute(1, 3)");
        let added = format!("{base}\n    def j(self):\n        return 3\n");
        for deleter_is_ours in [true, false] {
            let pair = |keeper: &str| {
                let out = if deleter_is_ours {
                    run(Language::Python, base, deleter, keeper)
                } else {
                    run(Language::Python, base, keeper, deleter)
                };
                // Base's `C.f`: named `A.g` when ours renamed it.
                let f = out
                    .iter()
                    .find(|c| c.base.is_some() && (c.name == "C.f" || c.name == "A.g"))
                    .unwrap_or_else(|| panic!("no C.f in {out:#?}"));
                let (gone, kept) = if deleter_is_ours {
                    (&f.ours, &f.theirs)
                } else {
                    (&f.theirs, &f.ours)
                };
                assert!(kept.index.is_some(), "{out:#?}");
                gone.index.is_some()
            };
            assert!(pair(&base.replace("return 0", "return 1")));
            assert!(!pair(&base.replace("return 4", "return 5")));
            assert!(!pair(&edited), "ours deletes: {deleter_is_ours}");
            assert!(!pair(&added), "ours deletes: {deleter_is_ours}");
        }
    }

    fn change_of<'a>(out: &'a [EntityChange], name: &str) -> &'a EntityChange {
        out.iter()
            .find(|c| c.kind != EntityKind::Interstitial && c.name == name)
            .unwrap_or_else(|| panic!("no entity {name} in {out:#?}"))
    }

    fn named(out: &[EntityChange]) -> Vec<&str> {
        out.iter()
            .filter(|c| c.kind != EntityKind::Interstitial)
            .map(|c| c.name.as_str())
            .collect()
    }

    const PY_BASE: &str = "\
def f(x):
    return x + 1


def g(y):
    return y * 2


def h(z):
    return z - 3


def i(w):
    return w / 4
";

    const TS_BASE: &str = "\
function f(x: number): number {
  return x + 1;
}

function g(y: number): number {
  return y * 2;
}

function h(z: number): number {
  return z - 3;
}

function i(w: number): number {
  return w / 4;
}
";

    /// (lang, base, changed side, entity, expected change on that side).
    fn cases() -> Vec<(Language, &'static str, String, &'static str, Change)> {
        let py = Language::Python;
        let ts = Language::TypeScript;
        vec![
            (py, PY_BASE, PY_BASE.to_string(), "g", Change::Unchanged),
            (
                py,
                PY_BASE,
                PY_BASE.replace("y * 2", "y * 20"),
                "g",
                Change::Modified,
            ),
            (
                py,
                PY_BASE,
                format!("{PY_BASE}\n\ndef k(v):\n    return v\n"),
                "k",
                Change::Added,
            ),
            (
                py,
                PY_BASE,
                PY_BASE.replace("def g(y):\n    return y * 2\n\n\n", ""),
                "g",
                Change::Deleted,
            ),
            (
                py,
                PY_BASE,
                format!(
                    "{}\n\ndef f(x):\n    return x + 1\n",
                    PY_BASE.replace("def f(x):\n    return x + 1\n\n\n", "")
                ),
                "f",
                Change::Moved,
            ),
            (
                py,
                PY_BASE,
                PY_BASE.replace("def g(y)", "def double(y)"),
                "double",
                Change::Renamed {
                    from: "g".to_string(),
                },
            ),
            (ts, TS_BASE, TS_BASE.to_string(), "h", Change::Unchanged),
            (
                ts,
                TS_BASE,
                TS_BASE.replace("z - 3", "z - 30"),
                "h",
                Change::Modified,
            ),
            (
                ts,
                TS_BASE,
                format!("{TS_BASE}\nfunction k(v: number): number {{\n  return v;\n}}\n"),
                "k",
                Change::Added,
            ),
            (
                ts,
                TS_BASE,
                TS_BASE.replace(
                    "function h(z: number): number {\n  return z - 3;\n}\n\n",
                    "",
                ),
                "h",
                Change::Deleted,
            ),
            (
                ts,
                TS_BASE,
                format!(
                    "{}\nfunction f(x: number): number {{\n  return x + 1;\n}}\n",
                    TS_BASE.replace(
                        "function f(x: number): number {\n  return x + 1;\n}\n\n",
                        ""
                    )
                ),
                "f",
                Change::Moved,
            ),
            (
                ts,
                TS_BASE,
                TS_BASE.replace("function h(", "function minusThree("),
                "minusThree",
                Change::Renamed {
                    from: "h".to_string(),
                },
            ),
        ]
    }

    #[test]
    fn each_change_type_on_ours() {
        for (lang, base, side, name, want) in cases() {
            let out = run(lang, base, &side, base);
            let c = change_of(&out, name);
            assert_eq!(c.ours.change, want, "{lang:?} ours {name}");
            let theirs_want = if want == Change::Added {
                Change::Absent
            } else {
                Change::Unchanged
            };
            assert_eq!(c.theirs.change, theirs_want, "{lang:?} theirs {name}");
        }
    }

    #[test]
    fn each_change_type_on_theirs() {
        for (lang, base, side, name, want) in cases() {
            let out = run(lang, base, base, &side);
            // The reported name is ours's, which keeps the old name.
            let lookup = match &want {
                Change::Renamed { from } => from.as_str(),
                _ => name,
            };
            let c = change_of(&out, lookup);
            assert_eq!(c.theirs.change, want, "{lang:?} theirs {name}");
            let ours_want = if want == Change::Added {
                Change::Absent
            } else {
                Change::Unchanged
            };
            assert_eq!(c.ours.change, ours_want, "{lang:?} ours {name}");
        }
    }

    #[test]
    fn untouched_entities_stay_unchanged_around_a_move() {
        let ours = format!(
            "{}\n\ndef f(x):\n    return x + 1\n",
            PY_BASE.replace("def f(x):\n    return x + 1\n\n\n", "")
        );
        let out = run(Language::Python, PY_BASE, &ours, PY_BASE);
        for name in ["g", "h", "i"] {
            assert_eq!(
                change_of(&out, name).ours.change,
                Change::Unchanged,
                "{name}"
            );
        }
    }

    #[test]
    fn rename_with_unchanged_body_is_detected() {
        let ours = TS_BASE.replace("function g(", "function twice(");
        let out = run(Language::TypeScript, TS_BASE, &ours, TS_BASE);
        let c = change_of(&out, "twice");
        assert_eq!(
            c.ours.change,
            Change::Renamed {
                from: "g".to_string()
            }
        );
        assert!(c.base.is_some() && c.theirs.index.is_some());
        assert_eq!(c.theirs.change, Change::Unchanged);
        assert!(!named(&out).contains(&"g"), "{:?}", named(&out));
    }

    #[test]
    fn private_member_rename_normalizes_its_own_name() {
        // The body mentions the private name on every line, so without
        // normalizing `#count` -> `#total` the similarity drops below the
        // rename threshold.
        let base = "\
class C {
  #count(n) {
    if (n <= 0) return this.#count;
    const a = this.#count(n - 1);
    return a + this.#count(n - 2);
  }
}
";
        let ours = base.replace("#count", "#total");
        let out = run(Language::JavaScript, base, &ours, base);
        assert_eq!(
            change_of(&out, "C.#total").ours.change,
            Change::Renamed {
                from: "C.#count".to_string()
            }
        );
        assert!(!named(&out).contains(&"C.#count"), "{:?}", named(&out));
    }

    #[test]
    fn recursive_rename_still_matches() {
        let base = "def fact(n):\n    return 1 if n == 0 else n * fact(n - 1)\n";
        let ours = "def factorial(n):\n    return 1 if n == 0 else n * factorial(n - 1)\n";
        let out = run(Language::Python, base, ours, base);
        assert_eq!(
            change_of(&out, "factorial").ours.change,
            Change::Renamed {
                from: "fact".to_string()
            }
        );
    }

    /// A line the rename left alone is unchanged, also when it holds the old
    /// name.
    #[test]
    fn a_rename_that_leaves_the_old_name_in_a_comment_is_a_rename() {
        for (lang, base, ours, now, was) in [
            (
                Language::TypeScript,
                "/** A. */\nclass A {\n  f() {\n  }\n}\n",
                "/** A. */\nclass Renamed {\n  f() {\n  }\n}\n",
                "Renamed",
                "A",
            ),
            (
                Language::Go,
                "package p\n\n// f adds one.\nfunc f(x int) int {\n\treturn x + 1\n}\n",
                "package p\n\n// f adds one.\nfunc inc(x int) int {\n\treturn x + 1\n}\n",
                "inc",
                "f",
            ),
        ] {
            let out = run(lang, base, ours, base);
            assert_eq!(
                change_of(&out, now).ours.change,
                Change::Renamed { from: was.into() },
                "{out:#?}"
            );
            assert!(!named(&out).contains(&was), "{out:#?}");
        }
    }

    /// Another class under another comment stays one deleted and one added.
    #[test]
    fn a_class_with_another_comment_is_not_a_rename() {
        let base = "/** A. */\nclass A {\n  f() {\n    one();\n  }\n}\n";
        let ours = "/** Not A. */\nclass K {\n  g() {\n    two();\n  }\n}\n";
        let out = run(Language::TypeScript, base, ours, base);
        assert_eq!(change_of(&out, "A").ours.change, Change::Deleted);
        assert_eq!(change_of(&out, "K").ours.change, Change::Added);
    }

    #[test]
    fn different_body_is_not_a_rename() {
        let base = "def f(x):\n    a = x + 1\n    b = a * 2\n    return b\n";
        let ours = "def k(x):\n    print(x)\n    log(x)\n    return None\n";
        let out = run(Language::Python, base, ours, base);
        assert_eq!(change_of(&out, "f").ours.change, Change::Deleted);
        assert_eq!(change_of(&out, "k").ours.change, Change::Added);
    }

    #[test]
    fn rename_threshold_is_configurable() {
        let base =
            "def f(x):\n    a = x + 1\n    b = a * 2\n    c = b - 1\n    d = c * c\n    return d\n";
        let ours =
            "def k(x):\n    a = x + 1\n    b = a * 3\n    c = b - 1\n    d = c * c\n    return d\n";
        let parse = |s| parse_entities(Language::Python, s).unwrap();
        let (b, o) = (parse(base), parse(ours));
        let src = Sources {
            base,
            ours,
            theirs: base,
        };
        let strict = MatchOptions {
            rename_threshold: 0.99,
            ..MatchOptions::default()
        };
        let out = match_entities_with(&b, &o, &b, src, &strict);
        assert_eq!(change_of(&out, "k").ours.change, Change::Added);
        let out = match_entities(&b, &o, &b, src);
        assert!(matches!(
            change_of(&out, "k").ours.change,
            Change::Renamed { .. }
        ));
    }

    #[test]
    fn every_pack_has_a_valid_rename_threshold() {
        for lang in Language::all() {
            let t = lang
                .pack()
                .expect("registered")
                .match_options()
                .rename_threshold;
            assert!(t > 0.0 && t <= 1.0, "{lang}: rename_threshold {t}");
            assert_eq!(MatchOptions::for_language(lang).rename_threshold, t);
        }
    }

    #[test]
    fn built_in_packs_keep_the_default_options() {
        let default = MatchOptions::default().rename_threshold;
        for lang in [Language::Python, Language::TypeScript, Language::Go] {
            assert_eq!(MatchOptions::for_language(lang).rename_threshold, default);
        }
    }

    #[test]
    fn out_of_range_threshold_falls_back_to_default() {
        let default = MatchOptions::default().rename_threshold;
        for bad in [0.0, -0.5, 1.5, f64::NAN, f64::INFINITY] {
            let opts = MatchOptions {
                rename_threshold: bad,
                ..MatchOptions::default()
            };
            assert_eq!(opts.checked().rename_threshold, default, "{bad}");
        }
        for good in [0.01, 0.5, 1.0] {
            let opts = MatchOptions {
                rename_threshold: good,
                ..MatchOptions::default()
            };
            assert_eq!(opts.checked().rename_threshold, good);
        }
    }

    #[test]
    fn same_addition_on_both_sides_is_one_entity() {
        let added = format!("{PY_BASE}\n\ndef k(v):\n    return v\n");
        let out = run(Language::Python, PY_BASE, &added, &added);
        let ks: Vec<_> = out.iter().filter(|c| c.name == "k").collect();
        assert_eq!(ks.len(), 1);
        assert_eq!(ks[0].ours.change, Change::Added);
        assert_eq!(ks[0].theirs.change, Change::Added);
    }

    #[test]
    fn output_follows_ours_with_theirs_additions_after_anchor() {
        let ours = PY_BASE.replace("def h(z)", "def ours_new():\n    pass\n\n\ndef h(z)");
        let theirs = PY_BASE.replace("def i(w)", "def theirs_new():\n    pass\n\n\ndef i(w)");
        let theirs = format!("def theirs_first():\n    pass\n\n\n{theirs}");
        let out = run(Language::Python, PY_BASE, &ours, &theirs);
        assert_eq!(
            named(&out),
            ["theirs_first", "f", "g", "ours_new", "h", "theirs_new", "i"]
        );
        assert_eq!(change_of(&out, "theirs_new").ours.change, Change::Absent);
    }

    /// An addition of theirs (`o`, after `c`) when ours renamed or moved `c`.
    #[test]
    fn an_addition_skips_only_an_anchor_that_was_renamed_and_moved() {
        let file = |names: &str| {
            let defs: Vec<_> = names
                .split_whitespace()
                .map(|n| format!("def {n}():\n    return \"{n}\"\n"))
                .collect();
            defs.join("\n\n")
        };
        // (ours, order)
        for (ours, want) in [
            // `c` deleted and a look-alike `u` added at the top.
            ("u a b d", "u a b o d"),
            // Renamed in place: `o` stays right after it.
            ("a b u d", "a b u o d"),
            // Moved under its own name: `o` follows it.
            ("c a b d", "c o a b d"),
        ] {
            let (base, ours, theirs) = (file("a b c d"), file(ours), file("a b c o d"));
            // The merge folds the blank lines between definitions into them.
            let [b, o, t] = [&base, &ours, &theirs].map(|s| {
                let mut v = parse_entities(Language::Python, s).unwrap();
                v.retain(is_named);
                v
            });
            let src = Sources {
                base: &base,
                ours: &ours,
                theirs: &theirs,
            };
            let out = match_entities(&b, &o, &t, src);
            assert_eq!(named(&out).join(" "), want);
        }
    }

    /// Only a class that also moved and has no members stops being a rename.
    #[test]
    fn unpair_empty_undoes_only_a_moved_rename_to_an_empty_class() {
        let base = "const w = 0;\n\nclass A {\n}\n";
        let full = "const w = 0;\n\nclass A {\n  f() {}\n}\n";
        for (base, ours, renamed) in [
            (base, "class B {\n}\n\nconst w = 0;\n", false),
            (base, "const w = 0;\n\nclass B {\n}\n", true),
            (full, "class B {\n}\n\nconst w = 0;\n", false),
            (full, "const w = 0;\n\nclass B {\n}\n", true),
            (full, "class B {\n  f() {}\n}\n\nconst w = 0;\n", true),
        ] {
            // A class is its header line alone, as in the merge's units.
            let [b, o] = [base, ours].map(|s| {
                let mut entities = parse_entities(Language::TypeScript, s).unwrap();
                for e in &mut entities {
                    if e.kind == EntityKind::Class {
                        e.span.end = e.span.start + s[e.span.start..].find('\n').unwrap() + 1;
                    }
                }
                entities
            });
            let src = Sources {
                base,
                ours,
                theirs: base,
            };
            let opts = MatchOptions::for_language(Language::TypeScript);
            for unpair in [false, true] {
                let out = match_entities_unless(&b, &o, &b, src, &opts, unpair);
                let want = if renamed || !unpair {
                    Change::Renamed { from: "A".into() }
                } else {
                    Change::Added
                };
                assert_eq!(change_of(&out, "B").ours.change, want, "{ours}");
            }
        }
    }

    #[test]
    fn entity_deleted_by_ours_keeps_its_place_in_output() {
        let ours = PY_BASE.replace("def g(y):\n    return y * 2\n\n\n", "");
        let theirs = PY_BASE.replace("y * 2", "y * 22");
        let out = run(Language::Python, PY_BASE, &ours, &theirs);
        assert_eq!(named(&out), ["f", "g", "h", "i"]);
        let g = change_of(&out, "g");
        assert_eq!(g.ours.change, Change::Deleted);
        assert_eq!(g.theirs.change, Change::Modified);

        // Deleted on both sides: still reported, after its base anchor.
        let out = run(Language::Python, PY_BASE, &ours, &ours);
        assert_eq!(named(&out), ["f", "g", "h", "i"]);
        let g = change_of(&out, "g");
        assert_eq!((g.ours.index, g.theirs.index), (None, None));
        assert_eq!(g.theirs.change, Change::Deleted);
    }

    /// A suite renamed together with a case edited past the rename
    /// threshold: the case follows its suite instead of reading as deleted
    /// and re-added (express db4a061 `test/app.js`), at any depth.
    #[test]
    fn members_follow_a_renamed_class_whatever_their_body_scores() {
        const BASE: &str = "\
describe('app', function(){
  describe('route', function(){
    it('returns the mounted path', function(){
      var app = express();
      var blog = express();
      var admin = express();
      app.use('/blog', blog);
      blog.use('/admin', admin);
      app.route.should.equal('/');
      blog.route.should.equal('/blog');
      admin.route.should.equal('/admin');
    })
  })
})
";
        let ours = BASE
            .replace("describe('app'", "describe('application'")
            .replace("describe('route'", "describe('mountpath'")
            .replace(".route.", ".mountpath.");
        let out = run(Language::JavaScript, BASE, &ours, BASE);
        let case = "describe('application').describe('mountpath').it('returns the mounted path')";
        assert_eq!(
            change_of(&out, case).ours.change,
            Change::Renamed {
                from: "describe('app').describe('route').it('returns the mounted path')".into()
            },
            "{out:#?}"
        );
        assert!(
            out.iter()
                .filter(|c| c.kind != EntityKind::Interstitial)
                .all(|c| !matches!(c.ours.change, Change::Added | Change::Deleted)),
            "no entity reads as added or deleted: {out:#?}"
        );

        // The same in a Python class: the method follows its class.
        const PY: &str = "\
class Route:
    def mounted(self):
        app = make()
        blog = make()
        app.use(blog)
        assert app.route == '/'
        assert blog.route == '/blog'
";
        let ours = PY
            .replace("class Route", "class Mountpath")
            .replace(".route", ".mountpath");
        let out = run(Language::Python, PY, &ours, PY);
        assert_eq!(
            change_of(&out, "Mountpath.mounted").ours.change,
            Change::Renamed {
                from: "Route.mounted".into()
            },
            "{out:#?}"
        );
    }

    /// Only members still unmatched on both ends follow: a member the side
    /// dropped stays deleted, a new one stays added, and one renamed apart
    /// from its class keeps the pairing similarity gave it.
    #[test]
    fn members_of_a_renamed_class_pair_only_by_their_own_name() {
        const PY: &str = "\
class Route:
    def mounted(self):
        a = 1
        b = 2
        return a + b

    def other(self):
        c = 3
        d = 4
        return c * d
";
        // `mounted` dropped, `fresh` added (with a body unlike it), and
        // `other` renamed to `kept` with its body unchanged.
        let ours = "\
class Mountpath:
    def fresh(self):
        return None

    def kept(self):
        c = 3
        d = 4
        return c * d
";
        let out = run(Language::Python, PY, ours, PY);
        assert_eq!(
            change_of(&out, "Route.mounted").ours.change,
            Change::Deleted,
            "{out:#?}"
        );
        assert_eq!(
            change_of(&out, "Mountpath.fresh").ours.change,
            Change::Added
        );
        assert_eq!(
            change_of(&out, "Mountpath.kept").ours.change,
            Change::Renamed {
                from: "Route.other".into()
            }
        );
    }

    /// Any two one-line suite headers score as a rename, so a suite deleted
    /// while another with a same-named but unrelated case is added must not
    /// pair their cases: the case's own code is the evidence.
    #[test]
    fn an_unrelated_case_does_not_follow_a_header_only_rename() {
        const BASE: &str = "\
describe('u4', function(){
  it('t', function(){
    v4x0;
    v4x1;
    v4x2;
  })
})
";
        let ours = "\
describe('new_t1', function(){
  it('t', function(){
    n_t1;
    m_t1;
  })
})
";
        let out = run(Language::JavaScript, BASE, ours, BASE);
        assert_eq!(
            change_of(&out, "describe('u4').it('t')").ours.change,
            Change::Deleted,
            "{out:#?}"
        );
        assert_eq!(
            change_of(&out, "describe('new_t1').it('t')").ours.change,
            Change::Added
        );
    }

    #[test]
    fn mismatched_sources_do_not_panic() {
        let b = parse_entities(Language::Python, PY_BASE).unwrap();
        let out = match_entities(
            &b,
            &b,
            &b,
            Sources {
                base: "",
                ours: "x",
                theirs: "",
            },
        );
        assert_eq!(out.len(), b.len());
    }

    #[test]
    fn helpers() {
        assert_eq!(identifier("Cls.method#2"), "method");
        assert_eq!(identifier("f"), "f");
        assert_eq!(identifier("C.#x"), "#x");
        assert_eq!(identifier("C.#x#2"), "#x");
        assert_eq!(identifier("Outer.Inner.#run"), "#run");
        assert_eq!(
            normalize("this.#x = x; #x in o", "C.#x"),
            "this.\u{0} = x; \u{0} in o"
        );
        assert_eq!(normalize("f(f1, f) + if_f", "f"), "\u{0}(f1, \u{0}) + if_f");
        assert_eq!(longest_increasing(&[1, 2, 3, 0]), [true, true, true, false]);
        assert_eq!(similarity("a\nb\nc\n", "a\nx\nc\n", 0.5), 2.0 * 2.0 / 6.0);
    }

    #[test]
    fn test_call_heads_normalize_like_identifiers() {
        let n = |body: &str, name: &str| normalize_test_call(body.to_string(), name);
        assert_eq!(
            n(
                "describe('app.route', function(){\n",
                "describe('app%2Eroute')"
            ),
            "\u{0}, function(){\n"
        );
        assert_eq!(
            n(
                "  it.only(\"a/b\", () => {\n",
                "describe('x').it%2Eonly('a%2Fb')"
            ),
            "  \u{0}, () => {\n"
        );
        // `#` and a literal `%23` in a title are different keys.
        assert_eq!(
            n("it('a#b', f)\n", "describe('s').it('a%23b')"),
            "\u{0}, f)\n"
        );
        assert_eq!(
            n("it('a%23b', f)\n", "describe('s').it('a%2523b')"),
            "\u{0}, f)\n"
        );
        assert_eq!(
            n("it('a%23b', f)\n", "describe('s').it('a%23b')"),
            "it('a%23b', f)\n"
        );
        // Not the head of that call, or not a test key: unchanged.
        for (body, name) in [
            ("xdescribe('a', f)\n", "describe('a')"),
            ("describe('b', f)\n", "describe('a')"),
            ("describe('a', f)\n", "C.m"),
        ] {
            assert_eq!(n(body, name), body, "{name}");
        }
    }
}
