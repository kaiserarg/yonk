//! One side deleted a container (a class, a `describe(...)` suite, a method
//! holding members) and the other side changed something inside it: added
//! a member, edited one, or edited the container's own header.
//!
//! Merged unit by unit, the deleting side wins every unit the other side
//! left alone (the container's header, its untouched members, its closer)
//! and only the changed member conflicts. That block then sits where the
//! container used to be with no header around it, often next to a stray
//! closer, so neither side of the conflict parses and picking either one
//! leaves broken code (bead yonk-89pk: nest 5d1b19bca65c `sse/e2e/*.spec.ts`,
//! express db4448dda88f `test/utils.js`).
//!
//! [`groups`] finds such containers; `merge_units` then writes each as one
//! conflict block: nothing on the deleting side, the whole container (header,
//! members, closer) on the keeping side. Picking either side gives that
//! side's code. Anything that does not line up exactly (units of the
//! container not contiguous, a unit the deleting side kept, duplicate names)
//! is left to the unit-by-unit merge, which still conflicts.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use super::{family, is_container, same_code, split_member, CLASS_END};
use crate::matching::{Change, EntityChange, Sources};
use crate::{Entity, EntityKind};

/// A container one side deleted while the other changed it, written as one
/// conflict block: the text each version holds between the two units around
/// the container, which all three versions keep (or the file's start and
/// end). Picking either side of the block gives that side's code there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Group {
    /// The change of the container's own unit (its header): the entity the
    /// conflict is reported against.
    pub head: usize,
    /// Byte ranges of the block in base, ours and theirs.
    pub ranges: [Range<usize>; 3],
}

impl Group {
    /// The block's (base, ours, theirs) texts; `None` if a range does not
    /// index its source.
    pub fn texts<'a>(&self, src: Sources<'a>) -> Option<(&'a str, &'a str, &'a str)> {
        let [b, o, t] = &self.ranges;
        Some((
            src.base.get(b.clone())?,
            src.ours.get(o.clone())?,
            src.theirs.get(t.clone())?,
        ))
    }
}

/// The groups, and for each change whose units the block holds the
/// group's index (those changes write nothing else). Only for nested merges
/// (members are units of their own).
pub(super) fn groups(
    changes: &[EntityChange],
    units: [&[Entity]; 3],
    src: Sources,
    nested: bool,
) -> (Vec<Group>, HashMap<usize, usize>) {
    let mut out = (Vec::new(), HashMap::new());
    // Cheap test first: a container or member that one side deleted and
    // the other kept.
    let one_sided = |c: &EntityChange| {
        (is_container(c.kind) || c.kind == EntityKind::Method)
            && c.base.is_some()
            && c.ours.index.is_some() != c.theirs.index.is_some()
    };
    if !nested || !changes.iter().any(one_sided) {
        return out;
    }
    // The change of each unit, per version.
    let mut at: [Vec<Option<usize>>; 3] = units.map(|u| vec![None; u.len()]);
    for (i, c) in changes.iter().enumerate() {
        for (v, idx) in [c.base, c.ours.index, c.theirs.index]
            .into_iter()
            .enumerate()
        {
            if let Some(slot) = idx.and_then(|x| at[v].get_mut(x)) {
                *slot = Some(i);
            }
        }
    }
    for ours_deleted in [true, false] {
        side_groups(changes, units, src, &at, ours_deleted, &mut out);
    }
    out
}

/// The name of the scope a change's unit is or closes: a container's or
/// member's own name, or the class a [`CLASS_END`] unit closes. `None` for
/// other units and for duplicate names (`#n` keys), which this leaves alone.
fn own_scope(c: &EntityChange) -> Option<&str> {
    let name = match c.kind {
        EntityKind::Interstitial => c.name.strip_prefix(CLASS_END)?,
        EntityKind::Method => &c.name,
        k if is_container(k) => &c.name,
        _ => return None,
    };
    (family(name) == name && !name.is_empty()).then_some(name)
}

/// A change's unit index in version `v` (0 base, 1 ours, 2 theirs).
fn index(c: &EntityChange, v: usize) -> Option<usize> {
    [c.base, c.ours.index, c.theirs.index][v]
}

fn side_groups(
    changes: &[EntityChange],
    units: [&[Entity]; 3],
    src: Sources,
    at: &[Vec<Option<usize>>; 3],
    ours_deleted: bool,
    (groups, of): &mut (Vec<Group>, HashMap<usize, usize>),
) {
    let (gone, keep) = if ours_deleted { (1, 2) } else { (2, 1) };
    let base = units[0];
    // Containers (and members, which may hold members) the deleting side
    // lost, by base name.
    let deleted: HashSet<&str> = changes
        .iter()
        .filter(|c| {
            (is_container(c.kind) || c.kind == EntityKind::Method) && index(c, gone).is_none()
        })
        .filter_map(|c| base.get(c.base?).map(|e| e.name.as_str()))
        .filter(|n| family(n) == *n)
        .collect();
    if deleted.is_empty() {
        return;
    }
    // Each change under a deleted container, by the outermost one.
    let mut by_root: Vec<(&str, Vec<usize>)> = Vec::new();
    for (i, c) in changes.iter().enumerate() {
        if of.contains_key(&i) {
            continue;
        }
        let Some(name) = own_scope(c) else { continue };
        let mut root = None;
        let mut s = name;
        loop {
            if deleted.contains(s) {
                root = Some(s);
            }
            match split_member(s) {
                Some((outer, _)) => s = outer,
                None => break,
            }
        }
        let Some(root) = root else { continue };
        match by_root.iter_mut().find(|(r, _)| *r == root) {
            Some((_, v)) => v.push(i),
            None => by_root.push((root, vec![i])),
        }
    }
    let texts = [src.base, src.ours, src.theirs];
    for (root, members) in by_root {
        let Some((group, held)) = group(changes, units, texts, at, root, &members, gone, keep)
        else {
            continue;
        };
        if held.iter().any(|i| of.contains_key(i)) {
            continue;
        }
        let g = groups.len();
        groups.push(group);
        for i in held {
            of.insert(i, g);
        }
    }
}

/// The group of container `root`, whose changes are `members`, with every
/// change it holds, if the keeping side changed it and the versions line up
/// around it.
#[allow(clippy::too_many_arguments)]
fn group(
    changes: &[EntityChange],
    units: [&[Entity]; 3],
    texts: [&str; 3],
    at: &[Vec<Option<usize>>; 3],
    root: &str,
    members: &[usize],
    gone: usize,
    keep: usize,
) -> Option<(Group, Vec<usize>)> {
    debug_assert_ne!(gone, keep);
    // The container's own unit, in base and on the keeping side.
    let head = members.iter().copied().find(|&i| {
        let c = &changes[i];
        c.kind != EntityKind::Interstitial && c.name == root
    })?;
    let hc = &changes[head];
    hc.base?;
    index(hc, keep)?;
    // The deleting side lost every unit of it.
    if members.iter().any(|&i| index(&changes[i], gone).is_some()) {
        return None;
    }
    // The keeping side added or changed something in it.
    let changed = members.iter().any(|&i| {
        let c = &changes[i];
        match (c.base, index(c, keep)) {
            (None, Some(_)) => true,
            (Some(_), Some(_)) => {
                let b = text(texts[0], units[0], c.base);
                let k = text(texts[keep], units[keep], index(c, keep));
                !matches!((b, k), (Some(b), Some(k)) if same_code(k, b))
            }
            _ => false,
        }
    });
    if !changed {
        return None;
    }
    // The container's units in base: a run with nothing else in it.
    let mut idx: Vec<usize> = members.iter().filter_map(|&i| changes[i].base).collect();
    idx.sort_unstable();
    let (&lo, &hi) = (idx.first()?, idx.last()?);
    if hi - lo + 1 != idx.len() {
        return None;
    }
    // The units around it, kept unchanged by all three versions (`None`:
    // the file's start or end). A unit next to it that a side changed goes
    // in the block too: often it changed because a closer moved into or out
    // of it (the deleting side's closer of the scope around the container,
    // which now also closes that scope; a class closer that led the next
    // function), and only a block between unchanged units gives exactly the
    // picked side's code, no closer written twice or lost.
    let mut held: Vec<usize> = members.to_vec();
    let mut anchor = |mut b: Option<usize>, step: fn(usize) -> Option<usize>| loop {
        let Some(x) = b.filter(|&x| x < units[0].len()) else {
            return Some(None);
        };
        let i = (*at[0].get(x)?)?;
        let c = &changes[i];
        let [bt, ot, tt] = [0, 1, 2].map(|v| text(texts[v], units[v], index(c, v)));
        // A neighbour some version lacks (a sibling the deleting side also
        // removed: express db4448dda88f `test/utils.js` deletes four suites
        // in a row) is a changed unit too: the block takes it in rather than
        // giving up on the group (bead yonk-elx5).
        let bt = bt?;
        if ot != Some(bt) || tt != Some(bt) {
            held.push(i);
            b = step(x);
            continue;
        }
        return Some(Some(c));
    };
    let before = anchor(lo.checked_sub(1), |x| x.checked_sub(1))?;
    let after = anchor(Some(hi + 1), |x| x.checked_add(1))?;
    let mut ranges: [Range<usize>; 3] = [0..0, 0..0, 0..0];
    for v in 0..3 {
        let lo = match before {
            Some(p) => index(p, v)? + 1,
            None => 0,
        };
        let hi = match after {
            Some(n) => index(n, v)?,
            None => units[v].len(),
        };
        if lo > hi {
            return None;
        }
        // Every unit between the anchors is the container's, or one the
        // side added that no other version has (the deleting side's new
        // closer for the scope around the container).
        for x in lo..hi {
            let i = (*at[v].get(x)?)?;
            let c = &changes[i];
            if held.contains(&i) {
                continue;
            }
            let only_here = (0..3).all(|w| w == v || index(c, w).is_none());
            if !only_here || v == 0 {
                return None;
            }
            held.push(i);
        }
        let start = match before {
            Some(p) => units[v].get(index(p, v)?)?.span.end,
            None => 0,
        };
        let end = match after {
            Some(n) => units[v].get(index(n, v)?)?.span.start,
            None => texts[v].len(),
        };
        if start > end {
            return None;
        }
        ranges[v] = start..end;
    }
    // A unit of the block that some version has outside it (a member the
    // keeping side moved away): not this case.
    let inside = |v: usize, i: usize| match index(&changes[i], v) {
        None => true,
        Some(x) => units[v]
            .get(x)
            .is_some_and(|e| ranges[v].start <= e.span.start && e.span.end <= ranges[v].end),
    };
    if !held.iter().all(|&i| (0..3).all(|v| inside(v, i))) {
        return None;
    }
    Some((Group { head, ranges }, held))
}

/// The members that one side added to a container (a class, a
/// `describe(...)` suite) that the other side deleted: a unit new on one
/// side whose name lies under (`C.m`, `describe('b').it('y')`) a container
/// base has and the other side lost. This includes added or modified trailing
/// statements in a suite's closing unit. Git's line merge can come out clean on
/// that by grafting the member onto the container before it (bead
/// yonk-o4pu: a suite deleted on one side, a test added to it on the other,
/// lands in the previous suite), so the entity merge's conflict stands.
pub(super) fn members_added_to_deleted<'a>(
    changes: &'a [EntityChange],
    units: [&[Entity]; 3],
) -> Vec<&'a EntityChange> {
    let added = |c: &&EntityChange| {
        if c.ours.index.is_some() == c.theirs.index.is_some() {
            return false;
        }
        // Statements after the final test share the suite's closing unit.
        // Git can graft those statements onto the preceding suite too.
        if c.kind == EntityKind::Interstitial {
            own_scope(c).is_some()
                && (c.base.is_none()
                    || c.ours.change == Change::Modified
                    || c.theirs.change == Change::Modified)
        } else {
            c.base.is_none()
        }
    };
    if !changes.iter().any(|c| added(&c)) {
        return Vec::new();
    }
    // Containers each side lost, by base name: [ours lost, theirs lost].
    let mut lost: [HashSet<&str>; 2] = [HashSet::new(), HashSet::new()];
    for c in changes {
        if !(is_container(c.kind) || c.kind == EntityKind::Method) {
            continue;
        }
        let Some(e) = c.base.and_then(|i| units[0].get(i)) else {
            continue;
        };
        for (gone, idx) in [c.ours.index, c.theirs.index].into_iter().enumerate() {
            if idx.is_none() {
                lost[gone].insert(e.name.as_str());
            }
        }
    }
    if lost.iter().all(HashSet::is_empty) {
        return Vec::new();
    }
    let to_lost = |c: &&EntityChange| {
        // The added unit, and what the other side lost.
        let (e, lost) = match (c.ours.index, c.theirs.index) {
            (Some(i), None) => (units[1].get(i), &lost[1]),
            (None, Some(i)) => (units[2].get(i), &lost[0]),
            _ => return false,
        };
        let Some(e) = e else {
            return false;
        };
        let mut s = e.name.as_str();
        if c.kind == EntityKind::Interstitial {
            let Some(scope) = own_scope(c) else {
                return false;
            };
            if lost.contains(scope) {
                return true;
            }
            s = scope;
        }
        while let Some((outer, _)) = split_member(s) {
            if lost.contains(outer) {
                return true;
            }
            s = outer;
        }
        false
    };
    changes.iter().filter(added).filter(to_lost).collect()
}

/// The text of unit `i` in `src`.
fn text<'a>(src: &'a str, units: &[Entity], i: Option<usize>) -> Option<&'a str> {
    src.get(units.get(i?)?.span.clone())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::merge::{merge_files_report, MergeOptions, MergeReport, MergeStrategy};
    use crate::parse::parse_entities;
    use crate::{Language, MergeOutcome};

    fn run(path: &str, base: &str, ours: &str, theirs: &str) -> MergeReport {
        merge_files_report(
            Path::new(path),
            base,
            ours,
            theirs,
            &MergeOptions::default(),
        )
        .expect("merge_files_report never errors")
    }

    /// The file with every conflict block resolved to one side (ours when
    /// `ours`), or `None` if the markers are malformed.
    fn pick(text: &str, ours: bool) -> Option<String> {
        let mut out = String::new();
        // 0: outside a block, 1: ours section, 2: base section, 3: theirs.
        let mut state = 0;
        for line in text.split_inclusive('\n') {
            let marker = |c: &str| line.starts_with(&c.repeat(7));
            state = match state {
                0 if marker("<") => 1,
                1 if marker("|") => 2,
                1 | 2 if marker("=") => 3,
                3 if marker(">") => 0,
                0 if marker("|") || marker("=") || marker(">") => return None,
                s => {
                    if s == 0 || (s == 1 && ours) || (s == 3 && !ours) {
                        out.push_str(line);
                    }
                    s
                }
            };
        }
        (state == 0).then_some(out)
    }

    /// The (ours, theirs) sections of the one conflict block in `text`.
    fn hunk(text: &str) -> (String, String) {
        let (mut ours, mut theirs) = (String::new(), String::new());
        let mut state = 0;
        for line in text.split_inclusive('\n') {
            let marker = |c: &str| line.starts_with(&c.repeat(7));
            state = match state {
                0 if marker("<") => 1,
                1 if marker("|") => 2,
                1 | 2 if marker("=") => 3,
                3 if marker(">") => 4,
                s => {
                    match s {
                        1 => ours.push_str(line),
                        3 => theirs.push_str(line),
                        _ => {}
                    }
                    s
                }
            };
        }
        (ours, theirs)
    }

    struct Case {
        name: &'static str,
        path: &'static str,
        lang: Language,
        base: &'static str,
        /// Deletes the container.
        deleter: &'static str,
        /// Changes something inside it.
        keeper: &'static str,
    }

    const SUITE: &str = "\
describe('a', function(){
  it('x', function(){
  })
})

describe('b', function(){
  it('p', function(){
    foo()
  })
})

describe('c', function(){
  it('q', function(){
  })
})
";

    const SUITE_NO_B: &str = "\
describe('a', function(){
  it('x', function(){
  })
})

describe('c', function(){
  it('q', function(){
  })
})
";

    const NESTED_TS: &str = "\
describe('Sse (Express)', () => {
  let app: App;

  describe('push', () => {
    it('sends', async () => {
      await send(app);
    });
  });

  describe('close', () => {
    it('closes', async () => {
      await close(app);
    });
  });
});
";

    const PY: &str = "\
def x():
    return 0


class C:
    def f(self):
        return 1


def g():
    return 2
";

    const PY_NO_C: &str = "\
def x():
    return 0


def g():
    return 2
";

    const TS_CLASS: &str = "\
export function a(): number {
  return 0;
}

export class C {
  f(): number {
    return 1;
  }
}

export function z(): number {
  return 9;
}
";

    const GO: &str = "\
package p

func a() int {
\treturn 0
}

type S struct {
\tA int
}

func z() int {
\treturn 9
}
";

    fn cases() -> Vec<Case> {
        let leak = |s: String| -> &'static str { Box::leak(s.into_boxed_str()) };
        vec![
            // express db4448dda88f `test/utils.js`: a test added to a
            // suite the other side deleted.
            Case {
                name: "js member added",
                path: "t.js",
                lang: Language::JavaScript,
                base: SUITE,
                deleter: SUITE_NO_B,
                keeper: leak(SUITE.replace(
                    "    foo()\n  })\n",
                    "    foo()\n  })\n\n  it('y', function(){\n    bar()\n  })\n",
                )),
            },
            Case {
                name: "js member edited",
                path: "t.js",
                lang: Language::JavaScript,
                base: SUITE,
                deleter: SUITE_NO_B,
                keeper: leak(SUITE.replace("foo()", "foo(1)")),
            },
            Case {
                name: "js header edited",
                path: "t.js",
                lang: Language::JavaScript,
                base: SUITE,
                deleter: SUITE_NO_B,
                keeper: leak(SUITE.replace("describe('b', function(){", "describe('b', function(done){")),
            },
            // nest 5d1b19bca65c `sse/e2e/express.spec.ts`: a nested suite.
            Case {
                name: "ts nested suite",
                path: "e2e/express.spec.ts",
                lang: Language::TypeScript,
                base: NESTED_TS,
                deleter: leak(NESTED_TS.replace(
                    "\n  describe('close', () => {\n    it('closes', async () => {\n      await close(app);\n    });\n  });\n",
                    "",
                )),
                keeper: leak(NESTED_TS.replace(
                    "      await close(app);\n    });\n",
                    "      await close(app);\n    });\n\n    it('reopens', async () => {\n      await open(app);\n    });\n",
                )),
            },
            // express db4448dda88f `test/utils.js` deletes four suites in a
            // row: the container's neighbour is gone from the deleting side
            // too (bead yonk-elx5).
            Case {
                name: "js sibling before also deleted",
                path: "t.js",
                lang: Language::JavaScript,
                base: SUITE,
                deleter: leak(SUITE_NO_B.replace(
                    "\ndescribe('c', function(){\n  it('q', function(){\n  })\n})\n",
                    "",
                )),
                keeper: leak(SUITE.replace("it('q', function(){\n", "it('q', function(){\n    q()\n")),
            },
            Case {
                name: "js sibling after also deleted",
                path: "t.js",
                lang: Language::JavaScript,
                base: SUITE,
                deleter: leak(SUITE_NO_B.replace(
                    "describe('a', function(){\n  it('x', function(){\n  })\n})\n\n",
                    "",
                )),
                keeper: leak(SUITE.replace("it('x', function(){\n", "it('x', function(){\n    x()\n")),
            },
            // Both nested suites gone on the deleting side.
            Case {
                name: "ts nested sibling also deleted",
                path: "e2e/express.spec.ts",
                lang: Language::TypeScript,
                base: NESTED_TS,
                deleter: leak(NESTED_TS.replace(
                    "\n  describe('push', () => {\n    it('sends', async () => {\n      await send(app);\n    });\n  });\n\n  describe('close', () => {\n    it('closes', async () => {\n      await close(app);\n    });\n  });\n",
                    "",
                )),
                keeper: leak(NESTED_TS.replace(
                    "      await close(app);\n    });\n",
                    "      await close(app);\n    });\n\n    it('reopens', async () => {\n      await open(app);\n    });\n",
                )),
            },
            Case {
                name: "py method added",
                path: "f.py",
                lang: Language::Python,
                base: PY,
                deleter: PY_NO_C,
                keeper: leak(PY.replace(
                    "        return 1\n",
                    "        return 1\n\n    def b(self):\n        return 20\n",
                )),
            },
            Case {
                name: "py method edited",
                path: "f.py",
                lang: Language::Python,
                base: PY,
                deleter: PY_NO_C,
                keeper: leak(PY.replace("return 1", "return 10")),
            },
            Case {
                name: "ts class method added",
                path: "f.ts",
                lang: Language::TypeScript,
                base: TS_CLASS,
                deleter: leak(TS_CLASS.replace(
                    "export class C {\n  f(): number {\n    return 1;\n  }\n}\n\n",
                    "",
                )),
                keeper: leak(TS_CLASS.replace(
                    "    return 1;\n  }\n",
                    "    return 1;\n  }\n\n  g(): number {\n    return 2;\n  }\n",
                )),
            },
            Case {
                name: "go struct field added",
                path: "f.go",
                lang: Language::Go,
                base: GO,
                deleter: leak(GO.replace("type S struct {\n\tA int\n}\n\n", "")),
                keeper: leak(GO.replace("\tA int\n", "\tA int\n\tB string\n")),
            },
        ]
    }

    /// Bead yonk-89pk: one side deleted a container, the other changed
    /// something in it. One conflict block holds the whole container, so
    /// either pick parses and is exactly that side's file.
    #[test]
    fn deleted_parent_conflicts_as_one_block() {
        for c in cases() {
            for deleter_is_ours in [true, false] {
                let (o, t) = if deleter_is_ours {
                    (c.deleter, c.keeper)
                } else {
                    (c.keeper, c.deleter)
                };
                let r = run(c.path, c.base, o, t);
                let text = r.outcome.text();
                let ctx = format!("{} (ours deletes: {deleter_is_ours}):\n{text}", c.name);
                assert_eq!(r.outcome.conflicts(), 1, "{ctx}");
                // Go structs merge as flat units: git's line merge, which
                // already gets this right.
                if r.strategy == MergeStrategy::Entity {
                    assert_eq!(r.entities.map(|e| e.conflicted), Some(1), "{ctx}");
                }
                for (ours, want) in [(true, o), (false, t)] {
                    let got = pick(text, ours).unwrap_or_else(|| panic!("markers: {ctx}"));
                    assert!(parse_entities(c.lang, &got).is_ok(), "{ctx}\n{got}");
                    assert_eq!(got, want, "pick ours={ours}: {ctx}");
                }
            }
        }
    }

    /// The deleting side's other edits and the keeping side's edits outside
    /// the container still merge; only the container conflicts.
    #[test]
    fn edits_outside_the_container_still_merge() {
        let base = SUITE;
        let deleter = SUITE_NO_B.replace("describe('a'", "describe('A'");
        let keeper = SUITE
            .replace("foo()", "foo(1)")
            .replace("it('q', function(){\n", "it('q', function(){\n    q()\n");
        for deleter_is_ours in [true, false] {
            let (o, t) = if deleter_is_ours {
                (deleter.as_str(), keeper.as_str())
            } else {
                (keeper.as_str(), deleter.as_str())
            };
            let r = run("t.js", base, o, t);
            let text = r.outcome.text();
            assert_eq!(r.outcome.conflicts(), 1, "{text}");
            let all_deleted = pick(text, deleter_is_ours).unwrap();
            let all_kept = pick(text, !deleter_is_ours).unwrap();
            let want_deleted = SUITE_NO_B
                .replace("describe('a'", "describe('A'")
                .replace("it('q', function(){\n", "it('q', function(){\n    q()\n");
            assert_eq!(all_deleted, want_deleted, "{text}");
            assert_eq!(
                all_kept,
                keeper.replace("describe('a'", "describe('A'"),
                "{text}"
            );
        }
    }

    /// Bead yonk-elx5: the real files from the benchmark (express
    /// db4448dda88f `test/utils.js`, nest 5d1b19bca65c `sse/e2e/*.spec.ts`,
    /// `tests/fixtures/deleted_parent_bench/`) conflict, and resolving every
    /// block to either side gives code that parses.
    #[test]
    fn bench_files_conflict_and_each_side_parses() {
        let root =
            crate::test_support::manifest_dir().join("../../tests/fixtures/deleted_parent_bench");
        let cases = [
            ("express_db4448d_test_utils", "js", Language::JavaScript),
            ("nest_5d1b19b_sse_express_spec", "ts", Language::TypeScript),
            ("nest_5d1b19b_sse_fastify_spec", "ts", Language::TypeScript),
        ];
        for (dir, ext, lang) in cases {
            let read = |v: &str| {
                std::fs::read_to_string(root.join(dir).join(format!("{v}.{ext}")))
                    .unwrap_or_else(|e| panic!("{dir}/{v}.{ext}: {e}"))
            };
            let (b, o, t) = (read("base"), read("ours"), read("theirs"));
            let r = run(&format!("f.{ext}"), &b, &o, &t);
            let text = r.outcome.text();
            assert!(r.outcome.conflicts() >= 1, "{dir}: must conflict\n{text}");
            assert_eq!(r.strategy, MergeStrategy::Entity, "{dir}");
            for ours in [true, false] {
                let got = pick(text, ours).unwrap_or_else(|| panic!("{dir}: markers\n{text}"));
                assert!(
                    parse_entities(lang, &got).is_ok(),
                    "{dir}: pick ours={ours} does not parse\n{got}"
                );
            }
        }
    }

    /// Bead yonk-o4pu: one side deleted a container and also changed the
    /// one before it (edited or added a member), the other added a member
    /// to the deleted one. Git's line merge is clean there, grafting the new
    /// member onto the previous container: a false clean merge. The entity
    /// merge's conflict stands, and either pick is exactly that side's file.
    #[test]
    fn member_added_to_deleted_container_never_merges_clean() {
        const PY_AC: &str = "\
class A:
    def a(self):
        return 0

    def b(self):
        return 1


class C:
    def f(self):
        return 1


def z():
    pass
";
        const TS_AC: &str = "\
class A {
  a() {
    return 0;
  }
}

class C {
  f() {
    return 1;
  }
}

function z() {}
";
        let add_y = |s: &str| {
            s.replace(
                "    foo()\n  })\n",
                "    foo()\n  })\n\n  it('y', function(){\n    bar()\n  })\n",
            )
        };
        let cases: Vec<(&str, &str, Language, &str, String, String)> = vec![
            (
                "js deleter edits the previous suite",
                "t.js",
                Language::JavaScript,
                SUITE,
                SUITE_NO_B.replace("it('x', function(){\n", "it('x', function(){\n    x()\n"),
                add_y(SUITE),
            ),
            (
                "js deleter adds to the previous suite",
                "t.js",
                Language::JavaScript,
                SUITE,
                SUITE_NO_B.replace(
                    "  })\n})\n\ndescribe('c'",
                    "  })\n\n  it('w', function(){\n    w(1, 2, 3)\n  })\n})\n\ndescribe('c'",
                ),
                add_y(SUITE),
            ),
            (
                "py deleter edits the previous class",
                "f.py",
                Language::Python,
                PY_AC,
                PY_AC.replace(
                    "        return 1\n\n\nclass C:\n    def f(self):\n        return 1\n",
                    "        return 10\n",
                ),
                PY_AC.replace(
                    "    def f(self):\n        return 1\n",
                    "    def f(self):\n        return 1\n\n    def g(self):\n        return 2\n",
                ),
            ),
            (
                "ts deleter edits the previous class",
                "f.ts",
                Language::TypeScript,
                TS_AC,
                TS_AC
                    .replace("return 0;", "return 10;")
                    .replace("class C {\n  f() {\n    return 1;\n  }\n}\n\n", ""),
                TS_AC.replace(
                    "    return 1;\n  }\n",
                    "    return 1;\n  }\n\n  g() {\n    return 2;\n  }\n",
                ),
            ),
        ];
        for (name, path, lang, base, deleter, keeper) in &cases {
            // The inputs are the false clean merge: git merges them cleanly.
            let git = crate::line::merge_lines(base, deleter, keeper, &Default::default());
            assert!(git.is_clean(), "{name}: git must be clean\n{}", git.text);
            for deleter_is_ours in [true, false] {
                let (o, t) = if deleter_is_ours {
                    (deleter.as_str(), keeper.as_str())
                } else {
                    (keeper.as_str(), deleter.as_str())
                };
                let r = run(path, base, o, t);
                let text = r.outcome.text();
                let ctx = format!("{name} (ours deletes: {deleter_is_ours}):\n{text}");
                assert_eq!(r.outcome.conflicts(), 1, "{ctx}");
                assert_eq!(r.strategy, MergeStrategy::Entity, "{ctx}");
                assert_eq!(r.entities.map(|e| e.conflicted), Some(1), "{ctx}");
                assert!(r.refused_clean, "{ctx}");
                for (ours, want) in [(true, o), (false, t)] {
                    let got = pick(text, ours).unwrap_or_else(|| panic!("markers: {ctx}"));
                    assert!(parse_entities(*lang, &got).is_ok(), "{ctx}\n{got}");
                    assert_eq!(got, want, "pick ours={ours}: {ctx}");
                }
                // The block: the deleter's side holds none of the container,
                // the keeper's holds its header and the new member.
                let (h_ours, h_theirs) = hunk(text);
                let (del, keep) = if deleter_is_ours {
                    (h_ours, h_theirs)
                } else {
                    (h_theirs, h_ours)
                };
                for gone in ["describe('b'", "class C", "  it('p'"] {
                    assert!(!del.contains(gone), "{gone} in deleter side: {ctx}");
                }
                let (header, member) = match *lang {
                    Language::JavaScript => ("describe('b'", "it('y'"),
                    Language::Python => ("class C", "def g("),
                    _ => ("class C", "g()"),
                };
                assert!(keep.contains(header), "header in keeper side: {ctx}");
                assert!(keep.contains(member), "member in keeper side: {ctx}");
            }
        }
    }

    /// The deleter edits the container's *next* neighbour; the keeper's own
    /// edit outside the container still merges around the one block.
    #[test]
    fn deleter_edits_next_neighbour_is_one_block() {
        let add_y = |s: &str| {
            s.replace(
                "    foo()\n  })\n",
                "    foo()\n  })\n\n  it('y', function(){\n    bar()\n  })\n",
            )
        };
        let deleter = SUITE_NO_B.replace("it('q', function(){\n", "it('q', function(){\n    q()\n");
        let keeper = add_y(SUITE);
        // The second keeper also edits outside the container.
        let keeper_out = keeper.replace("describe('a'", "describe('A'");
        for (keeper, outside) in [(keeper.as_str(), false), (keeper_out.as_str(), true)] {
            for deleter_is_ours in [true, false] {
                let (o, t) = if deleter_is_ours {
                    (deleter.as_str(), keeper)
                } else {
                    (keeper, deleter.as_str())
                };
                let r = run("t.js", SUITE, o, t);
                let text = r.outcome.text();
                let ctx = format!("ours deletes: {deleter_is_ours}:\n{text}");
                assert_eq!(r.outcome.conflicts(), 1, "{ctx}");
                assert_eq!(r.entities.map(|e| e.conflicted), Some(1), "{ctx}");
                let (h_ours, h_theirs) = hunk(text);
                let (del, keep) = if deleter_is_ours {
                    (h_ours, h_theirs)
                } else {
                    (h_theirs, h_ours)
                };
                assert!(!del.contains("describe('b'"), "{ctx}");
                assert!(
                    keep.contains("describe('b'") && keep.contains("it('y'"),
                    "{ctx}"
                );
                if outside {
                    // The keeper's outside edit merged around the block.
                    assert!(!keep.contains("describe('A'"), "{ctx}");
                    assert!(text.contains("describe('A'"), "{ctx}");
                }
                // The deleter's edit to the next container merges outside
                // the block, so each pick is its side's file plus that edit.
                for ours in [true, false] {
                    let got = pick(text, ours).unwrap_or_else(|| panic!("markers: {ctx}"));
                    assert!(parse_entities(Language::JavaScript, &got).is_ok(), "{ctx}");
                    assert!(got.contains("    q()\n"), "{ctx}");
                    assert_eq!(
                        got.contains("describe('b'"),
                        ours != deleter_is_ours,
                        "{ctx}"
                    );
                    assert_eq!(got.contains("describe('A'"), outside, "{ctx}");
                }
            }
        }
    }

    /// A member added to a container the other side kept still merges
    /// cleanly next to the other side's delete of another container.
    #[test]
    fn member_added_next_to_a_deleted_container_merges_clean() {
        let keeper = SUITE.replace(
            "it('q', function(){\n  })\n",
            "it('q', function(){\n  })\n\n  it('r', function(){\n  })\n",
        );
        let want = SUITE_NO_B.replace(
            "it('q', function(){\n  })\n",
            "it('q', function(){\n  })\n\n  it('r', function(){\n  })\n",
        );
        for (o, t) in [(SUITE_NO_B, keeper.as_str()), (keeper.as_str(), SUITE_NO_B)] {
            let r = run("t.js", SUITE, o, t);
            assert_eq!(r.outcome, MergeOutcome::Clean(want.clone()));
        }
    }

    /// A container one side deleted and the other left alone is deleted
    /// cleanly, as before.
    #[test]
    fn untouched_deleted_container_merges_clean() {
        let keeper = SUITE.replace("it('q', function(){\n", "it('q', function(){\n    q()\n");
        let want = SUITE_NO_B.replace("it('q', function(){\n", "it('q', function(){\n    q()\n");
        for (o, t) in [(SUITE_NO_B, keeper.as_str()), (keeper.as_str(), SUITE_NO_B)] {
            let r = run("t.js", SUITE, o, t);
            assert_eq!(r.outcome, MergeOutcome::Clean(want.clone()));
        }
    }

    type MoveCase = (&'static str, &'static str, Language, String, String, String);

    fn move_cases() -> Vec<MoveCase> {
        const PY: &str = "\
class A:
    def a(self):
        return 0


class C:
    def f(self):
        return compute(1, 2)


def z():
    pass
";
        const TS: &str = "\
class A {
  a() {
    return 0;
  }
}

class C {
  f() {
    return compute(1, 2);
  }
}

function z() {}
";
        let empty = SUITE.replace("    foo()\n", "");
        // The deleting side's new member in suite `a`.
        let add_to_a = |body: &str| {
            SUITE_NO_B.replace(
                "  })\n})\n\ndescribe('c'",
                &format!("  }})\n\n  it('w', function(){{\n{body}  }})\n}})\n\ndescribe('c'"),
            )
        };
        let add_y = |s: &str, after: &str| {
            s.replace(
                after,
                &format!("{after}\n  it('y', function(){{\n    bar()\n  }})\n"),
            )
        };
        vec![
            (
                "js renamed, same body",
                "t.js",
                Language::JavaScript,
                SUITE.to_string(),
                add_to_a("    foo()\n"),
                add_y(SUITE, "    foo()\n  })\n"),
            ),
            (
                "js renamed, empty bodies",
                "t.js",
                Language::JavaScript,
                empty.clone(),
                add_to_a(""),
                add_y(&empty, "  it('p', function(){\n  })\n"),
            ),
            (
                "js moved with its name",
                "t.js",
                Language::JavaScript,
                SUITE.to_string(),
                add_to_a("    foo()\n").replace("it('w'", "it('p'"),
                add_y(SUITE, "    foo()\n  })\n"),
            ),
            (
                "py renamed",
                "f.py",
                Language::Python,
                PY.to_string(),
                PY.replace(
                    "        return 0\n\n\nclass C:\n    def f(self):\n",
                    "        return 0\n\n    def g(self):\n",
                ),
                PY.replace(
                    "        return compute(1, 2)\n",
                    "        return compute(1, 2)\n\n    def h(self):\n        return 3\n",
                ),
            ),
            (
                "ts renamed",
                "f.ts",
                Language::TypeScript,
                TS.to_string(),
                TS.replace(
                    "    return 0;\n  }\n}\n\nclass C {\n  f() {\n",
                    "    return 0;\n  }\n\n  g() {\n",
                ),
                TS.replace(
                    "    return compute(1, 2);\n  }\n",
                    "    return compute(1, 2);\n  }\n\n  h() {\n    return 3;\n  }\n",
                ),
            ),
        ]
    }

    #[test]
    fn member_moved_out_of_a_deleted_container_and_edited_is_one_block() {
        let mut cases = move_cases();
        let py = "class A:
    def a(self):
        return 0


class C:
    def f(self):
        return compute(1, 2)


def z():
    pass
";
        cases.push((
            "py top level",
            "f.py",
            Language::Python,
            py.into(),
            py.replace("class C:\n    def f(self):\n        ", "def f():\n    "),
            String::new(),
        ));
        for (name, path, lang, base, deleter, _) in cases {
            let (header, edit, keeper) = if lang == Language::JavaScript {
                let keeper = if base.contains("foo()") {
                    base.replace("foo()", "foo(1)")
                } else {
                    base.replace("it('p', function(){\n", "it('p', function(){\n    foo(1)\n")
                };
                ("describe('b'", "foo(1)", keeper)
            } else {
                (
                    "class C",
                    "compute(1, 3)",
                    base.replace("compute(1, 2)", "compute(1, 3)"),
                )
            };
            let carried = name == "js moved with its name"
                && crate::line::merge_lines(&base, &deleter, &keeper, &Default::default())
                    .is_clean();
            for gone in [true, false] {
                let (o, t) = if gone {
                    (&deleter, &keeper)
                } else {
                    (&keeper, &deleter)
                };
                let r = run(path, &base, o, t);
                let text = r.outcome.text();
                let ctx = format!("{name} (ours deletes: {gone}):\n{text}");
                if carried {
                    assert!(matches!(r.outcome, MergeOutcome::Clean(_)), "{ctx}");
                    assert_eq!(text.matches(edit).count(), 1, "{ctx}");
                    assert!(!text.contains(header), "{ctx}");
                    continue;
                }
                assert_eq!(r.outcome.conflicts(), 1, "{ctx}");
                assert_eq!(r.strategy, MergeStrategy::Entity, "{ctx}");
                assert_eq!(r.entities.map(|e| e.conflicted), Some(1), "{ctx}");
                let (left, right) = hunk(text);
                let (deleted, kept) = if gone { (left, right) } else { (right, left) };
                assert!(!deleted.contains(header), "{ctx}");
                assert!(kept.contains(header) && kept.contains(edit), "{ctx}");
                for (ours, want) in [(true, o), (false, t)] {
                    let got = pick(text, ours).unwrap_or_else(|| panic!("markers: {ctx}"));
                    assert!(parse_entities(lang, &got).is_ok(), "{ctx}");
                    assert_eq!(&got, want, "{ctx}");
                }
            }
        }
    }

    /// Bead yonk-dnna: the deleting side also added a member to another
    /// container, its body close to (or the same as) a member of the
    /// deleted one, and the matcher paired the two as a rename. The keeping
    /// side's new member then landed next to the renamed member, in the
    /// other container, so its side of the conflict was not its file. Now
    /// the conflict stands and either pick is exactly that side's file.
    #[test]
    fn member_renamed_out_of_a_deleted_container_keeps_the_keepers_side() {
        let cases = move_cases();
        for (name, path, lang, base, deleter, keeper) in &cases {
            assert_ne!(deleter, base, "{name}: deleter unchanged");
            assert_ne!(keeper, base, "{name}: keeper unchanged");
            for deleter_is_ours in [true, false] {
                let (o, t) = if deleter_is_ours {
                    (deleter.as_str(), keeper.as_str())
                } else {
                    (keeper.as_str(), deleter.as_str())
                };
                let r = run(path, base, o, t);
                let text = r.outcome.text();
                let ctx = format!("{name} (ours deletes: {deleter_is_ours}):\n{text}");
                assert!(r.outcome.conflicts() >= 1, "{ctx}");
                for (ours, want) in [(true, o), (false, t)] {
                    let got = pick(text, ours).unwrap_or_else(|| panic!("markers: {ctx}"));
                    assert!(parse_entities(*lang, &got).is_ok(), "{ctx}\n{got}");
                    assert_eq!(got, want, "pick ours={ours}: {ctx}");
                }
            }
        }
    }

    #[test]
    fn suite_tail_is_not_grafted_onto_previous_suite() {
        let base = r"function first() {}

describe('C0', function () {
  it('m0', function () {
    const v0 = 0;
    return x;
  });
});

describe('C1', function () {
  it('m10', function () {
    const v10 = 10;
    return x;
  });
});

function last() {}
";
        let deleted = r"function first() {}

describe('C0', function () {
  it('m0', function () {
    const v0 = 0;
    const v201 = 201;
    return x;
  });
});

function last() {}
";
        let kept = r"function first() {}

describe('C0', function () {
  it('m0', function () {
    const v0 = 0;
    return x;
  });
});

describe('C1', function () {
  it('m10', function () {
    const v10 = 10;
    return x;
  });
  stop(v999);
});

function last() {}
";
        for (ours, theirs) in [(deleted, kept), (kept, deleted)] {
            let r = run("gen.spec.ts", base, ours, theirs);
            assert!(r.outcome.conflicts() > 0, "{}", r.outcome.text());
            assert_eq!(pick(r.outcome.text(), true).as_deref(), Some(ours));
            assert_eq!(pick(r.outcome.text(), false).as_deref(), Some(theirs));
        }
    }
}
