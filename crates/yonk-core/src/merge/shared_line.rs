//! Keep definitions on a shared line together through matching and emission.
use super::{family, starts_mid_line, Entity, EntityKind};
use std::collections::{HashMap, HashSet};
use std::ops::Range;

fn scope(name: &str) -> &str {
    family(name)
        .rsplit_once('.')
        .map_or("", |(parent, _)| parent)
}

fn groups(units: &[Entity], src: &str) -> Option<Vec<Range<usize>>> {
    let mut ranges: Vec<Range<usize>> = Vec::new();
    let mut start = None;
    for (i, u) in units.iter().enumerate() {
        if u.span.is_empty() {
            continue;
        }
        if !starts_mid_line(std::slice::from_ref(u), src) {
            start = Some(i);
            continue;
        }
        let first = start?;
        let head = &units[first];
        if head.kind == EntityKind::Interstitial
            || head.kind != u.kind
            || scope(&head.name) != scope(&u.name)
            || family(&head.name) != head.name
            || family(&u.name) != u.name
        {
            return None;
        }
        if let Some(last) = ranges.last_mut().filter(|r| r.start == first) {
            last.end = i + 1;
        } else {
            ranges.push(first..i + 1);
        }
    }
    Some(ranges)
}

/// A group's first name represents the whole line. Never hide the other
/// names from delete-vs-change and unbound checks if a base group disappears.
/// Return the joined base indices so callers can avoid single-statement
/// heuristics on these units. On failure leave all three inputs untouched.
pub(super) fn join(v: [&mut Vec<Entity>; 3], srcs: [&str; 3]) -> Option<HashSet<usize>> {
    let [Some(b), Some(o), Some(t)] = std::array::from_fn(|i| groups(v[i], srcs[i])) else {
        return None;
    };
    let plans = [b, o, t];
    if plans.iter().all(Vec::is_empty) {
        return Some(HashSet::new());
    }

    // Compare each ordered list once by its first name. A member must
    // also keep the same group key even when the first name changes.
    let mut lists = HashMap::new();
    let mut owners = HashMap::new();
    for (units, ranges) in v.iter().zip(&plans) {
        for range in ranges {
            let members: Vec<_> = units[range.clone()]
                .iter()
                .filter(|u| !u.span.is_empty())
                .map(|u| u.name.as_str())
                .collect();
            let first = units[range.start].key();
            for &name in &members {
                if owners.insert(name, first).is_some_and(|old| old != first) {
                    return None;
                }
            }
            if lists.entry(first).or_insert_with(|| members.clone()) != &members {
                return None;
            }
        }
    }
    // Reject duplicate occurrences and standalone members. After removing
    // grouped names, no names belonging to a group elsewhere may remain.
    for (units, ranges) in v.iter().zip(&plans) {
        let mut seen = HashSet::new();
        for u in units.iter().filter(|u| !u.span.is_empty()) {
            if owners.contains_key(u.name.as_str()) && !seen.insert(u.name.as_str()) {
                return None;
            }
        }
        if plans[0]
            .iter()
            .any(|r| !seen.contains(v[0][r.start].name.as_str()))
        {
            return None;
        }
        for range in ranges {
            for u in &units[range.clone()] {
                seen.remove(u.name.as_str());
            }
        }
        if !seen.is_empty() {
            return None;
        }
    }

    let mut joined = HashSet::new();
    let mut removed = 0;
    for r in &plans[0] {
        joined.insert(r.start - removed);
        removed += r.len() - 1;
    }
    for (units, ranges) in v.into_iter().zip(plans) {
        for r in &ranges {
            units[r.start].span.end = units[r.end - 1].span.end;
        }
        let mut ranges = ranges.into_iter().peekable();
        let mut i = 0;
        let mut skip_until = 0;
        units.retain(|_| {
            let keep = i >= skip_until;
            if let Some(range) = ranges.next_if(|r| r.start == i) {
                skip_until = range.end;
            }
            i += 1;
            keep
        });
    }
    Some(joined)
}

#[cfg(test)]
mod tests {
    use super::super::{comments, parse_entities, units, Language};
    use super::*;

    fn parsed(lang: Language, src: &str) -> Vec<Entity> {
        units(
            parse_entities(lang, src).unwrap(),
            src,
            lang.nests_members(),
            comments::openers(lang),
            &HashSet::new(),
        )
    }

    #[test]
    fn stable_chains_keep_the_first_key_and_tile_the_source() {
        for (lang, src, removed) in [
            (Language::Python, "class A:\n    x: int = 1; y = 2\n", 1),
            (Language::TypeScript, "class A {\n  x = 1; y = 2;\n}\n", 1),
            (Language::TypeScript, "function f() {} function g() {}\n", 1),
            (
                Language::Go,
                "package main\n\nfunc f() {}; func g() {}\n",
                1,
            ),
            (
                Language::TypeScript,
                "class A {\n  x = 1; y = 2; z = 3; // end\n}\n",
                2,
            ),
            (
                Language::TypeScript,
                "function f() {\n  return 1;\n} function g() {}\n",
                1,
            ),
        ] {
            let original = parsed(lang, src);
            let [mut b, mut o, mut t] = std::array::from_fn(|_| original.clone());
            assert!(
                join([&mut b, &mut o, &mut t], [src; 3]).is_some(),
                "{src}: {original:?}"
            );
            for v in [b, o, t] {
                assert_eq!(v.len() + removed, original.len(), "{src}: {original:?}");
                assert!(!starts_mid_line(&v, src));
                assert_eq!(
                    v.iter().map(|u| &src[u.span.clone()]).collect::<String>(),
                    src
                );
                for u in v {
                    assert!(original
                        .iter()
                        .any(|e| e.span.start == u.span.start && e.key() == u.key()));
                }
            }
        }
    }

    #[test]
    fn unstable_groups_decline_without_mutation() {
        let base = "function f() {} function g() {}\n";
        for other in [
            "function f() {}\nfunction g() {}\n",
            "function g() {} function f() {}\n",
            "function f() {} function h() {}\n",
            "function f() {} function g() {} function h() {}\n",
            "function f() {}\n",
            "",
        ] {
            let srcs = [base, base, other];
            let original = srcs.map(|s| parsed(Language::TypeScript, s));
            let [mut b, mut o, mut t] = original.clone();
            assert!(join([&mut b, &mut o, &mut t], srcs).is_none(), "{other}");
            assert_eq!([b, o, t], original);
        }
    }

    #[test]
    fn joined_indices_account_for_prior_groups_and_empty_spans() {
        let src = "function f() {} function g() {}\nfunction h() {} function i() {}\n";
        let mut b = parsed(Language::TypeScript, src);
        let at = b[1].span.start;
        b.insert(
            1,
            Entity {
                kind: EntityKind::Interstitial,
                name: String::new(),
                span: at..at,
            },
        );
        let mut o = parsed(Language::TypeScript, src);
        let mut t = o.clone();
        assert_eq!(
            join([&mut b, &mut o, &mut t], [src; 3]),
            Some(HashSet::from([0, 1]))
        );
        assert_eq!(b, o);
        assert_eq!(b, t);
    }

    #[test]
    fn incompatible_members_decline() {
        let src = "function f() {} function g() {}\n";
        for (kind, name) in [
            (EntityKind::Interstitial, ""),
            (EntityKind::Class, "g"),
            (EntityKind::Function, "g#2"),
            (EntityKind::Function, "A.g"),
        ] {
            let mut b = parsed(Language::TypeScript, src);
            b[1].kind = kind;
            b[1].name = name.into();
            let mut o = b.clone();
            let mut t = b.clone();
            assert!(join([&mut b, &mut o, &mut t], [src; 3]).is_none());
        }
    }
}
