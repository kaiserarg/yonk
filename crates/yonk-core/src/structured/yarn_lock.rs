//! 3-way merge of `yarn.lock`, both the v1 format and berry's (v2+, YAML).
//!
//! An entry is its descriptor line (`"a@^1.0.0", a@^1.2.0:`, or berry's
//! `"a@npm:^1.0.0":`) and the indented lines under it; entries are
//! separated by one blank line, and the descriptor line is the key. The
//! header comments are the preamble; berry's `__metadata` entry is an entry
//! like any other. Entries merge as described in `structured::blocks`: an entry
//! changed on both sides merges only when the sides just added or removed
//! different lines of its `dependencies:` map (berry's workspace entry when
//! each side added a dependency); and per package name, the merged entries
//! must be exactly ours or theirs, so two sides that each re-resolved the
//! same package conflict.
//!
//! Entries are written in yarn's order: `__metadata` first, then by first
//! descriptor (quotes removed, byte order); an input in another order is
//! [`Structured::Unsupported`], as is any descriptor listed by two entries.
//!
//! The merged file is checked as well: a descriptor in two entries (one side
//! folded `a@^1.2.0` into an existing entry while the other added it on its
//! own), or a dependency that resolved to an entry on ours or theirs but to
//! none in the result, is a [`Structured::Conflict`].

use super::blocks::{self, Block, Doc, Failure, Part};
use super::Structured;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

/// Merge three versions of a `yarn.lock`. See the module docs.
pub fn merge(base: &str, ours: &str, theirs: &str) -> Structured {
    let (Some(b), Some(o), Some(t)) = (parse(base), parse(ours), parse(theirs)) else {
        return Structured::Unsupported;
    };
    let text = match blocks::merge(&b, &o, &t, order, |k: &&str| Some(package_name(k)), true) {
        Ok(text) => text,
        Err(Failure::Unsupported) => return Structured::Unsupported,
        Err(Failure::Conflict(Part::Block(k))) => return Structured::conflict_on(package_name(k)),
        Err(Failure::Conflict(Part::Pre)) => return Structured::conflict_on("(preamble)"),
        Err(Failure::Conflict(Part::Post)) => return Structured::conflict_on("(postamble)"),
    };
    // The block merger treats dependency lines as a set. Removing a line
    // and replacing its range both delete the old line, masking a conflict.
    let mut left = o.blocks.iter().peekable();
    let mut right = t.blocks.iter().peekable();
    for base in &b.blocks {
        for side in [&mut left, &mut right] {
            while side.next_if(|e| order(&e.key, &base.key).is_lt()).is_some() {}
        }
        let (Some(l), Some(r)) = (left.peek(), right.peek()) else {
            break;
        };
        if l.key == base.key
            && r.key == base.key
            && l.text != base.text
            && r.text != base.text
            && l.text != r.text
            && divergent_deps(base.text, l.text, r.text)
        {
            return Structured::conflict_on(package_name(base.key));
        }
    }
    let Some(m) = parse_entries(&text) else {
        return Structured::unnamed_conflict();
    };
    let Some(md) = descriptor_set(&m) else {
        // A descriptor in two entries.
        return Structured::unnamed_conflict();
    };
    let (Some(od), Some(td)) = (descriptor_set(&o), descriptor_set(&t)) else {
        return Structured::Unsupported;
    };
    let broken = m.blocks.iter().find(|e| {
        deps(e.text).any(|(name, range)| {
            !resolves(&md, name, range)
                && (resolves(&od, name, range) || resolves(&td, name, range))
        })
    });
    match broken {
        Some(e) => Structured::conflict_on(package_name(e.key)),
        None => Structured::Clean(text),
    }
}

/// Parse and check that no descriptor is listed twice.
fn parse(text: &str) -> Option<Doc<'_, &str>> {
    let d = parse_entries(text)?;
    descriptor_set(&d)?;
    Some(d)
}

/// Split a `yarn.lock` into entries; `None` unless it prints back byte for
/// byte.
fn parse_entries(text: &str) -> Option<Doc<'_, &str>> {
    if !text.ends_with('\n') || text.contains('\r') {
        return None;
    }
    let mut doc = Doc {
        pre: "",
        blocks: Vec::new(),
        post: "",
    };
    let mut pos = 0;
    let mut in_pre = true;
    let mut entry: Option<(usize, &str)> = None; // start, key line
    let mut blank_before = true;
    for l in text.split_inclusive('\n') {
        let line = &l[..l.len() - 1];
        let start = pos;
        pos += l.len();
        let is_key = !line.is_empty() && !line.starts_with([' ', '#']);
        if in_pre {
            if !is_key {
                blank_before = line.is_empty();
                continue;
            }
            if !blank_before {
                return None;
            }
            in_pre = false;
            doc.pre = &text[..start];
        }
        if is_key {
            if entry.is_some() || !blank_before || !line.ends_with(':') {
                return None;
            }
            entry = Some((start, line));
        } else if line.is_empty() {
            let (s, key) = entry.take()?;
            doc.blocks.push(Block {
                key,
                text: &text[s..start],
            });
        } else if !line.starts_with("  ") || entry.is_none() {
            return None;
        }
        blank_before = line.is_empty();
    }
    if let Some((s, key)) = entry {
        doc.blocks.push(Block {
            key,
            text: &text[s..],
        });
    }
    (!doc.blocks.is_empty() && doc.render() == text).then_some(doc)
}

/// The package name of an entry: `"@s/a@^1", "@s/a@^2":` gives `@s/a`.
fn package_name(key: &str) -> &str {
    let d = first(key);
    match d.get(1..).and_then(|rest| rest.find('@')) {
        Some(i) => &d[..i + 1],
        None => d,
    }
}

fn first(key: &str) -> &str {
    descriptors(key).next().unwrap_or("")
}

/// The descriptors of a key line: `"a@^1", a@^2:` gives `a@^1`, `a@^2`.
fn descriptors(key: &str) -> impl Iterator<Item = &str> {
    let key = key.strip_suffix(':').unwrap_or(key);
    key.split(", ").map(unquote)
}

fn unquote(s: &str) -> &str {
    s.strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(s)
}

/// Every descriptor; `None` if one is listed twice.
fn descriptor_set<'a>(d: &Doc<'a, &'a str>) -> Option<HashSet<&'a str>> {
    let mut set = HashSet::with_capacity(d.blocks.len() * 2);
    for b in &d.blocks {
        for desc in descriptors(b.key) {
            if !set.insert(desc) {
                return None;
            }
        }
    }
    Some(set)
}

/// `__metadata` first, then first descriptor, then the whole key.
fn order(a: &&str, b: &&str) -> Ordering {
    let meta = |k: &str| k != "__metadata:";
    meta(a)
        .cmp(&meta(b))
        .then_with(|| first(a).cmp(first(b)))
        .then_with(|| a.cmp(b))
}

/// `(name, range)` for every line under `dependencies:` or
/// `optionalDependencies:`: v1 `    name "range"`, berry `    name: range`.
fn deps(entry: &str) -> impl Iterator<Item = (&str, &str)> {
    let mut in_deps = false;
    entry.lines().skip(1).filter_map(move |l| {
        if let Some(head) = l.strip_prefix("  ").filter(|h| !h.starts_with(' ')) {
            in_deps = matches!(head, "dependencies:" | "optionalDependencies:");
            return None;
        }
        if !in_deps {
            return None;
        }
        let s = l.trim();
        let (name, rest) = if let Some(q) = s.strip_prefix('"') {
            let end = q.find('"')?;
            (&q[..end], &q[end + 1..])
        } else {
            let end = s.find(' ')?;
            (s[..end].trim_end_matches(':'), &s[end..])
        };
        let range = unquote(rest.trim_start_matches(':').trim());
        Some((name, range))
    })
}

fn divergent_deps(base: &str, ours: &str, theirs: &str) -> bool {
    fn ranges(entry: &str) -> HashMap<&str, Vec<&str>> {
        let mut map = HashMap::new();
        for (name, range) in deps(entry) {
            map.entry(name).or_insert_with(Vec::new).push(range);
        }
        map
    }
    let (b, o, t) = (ranges(base), ranges(ours), ranges(theirs));
    o.keys().chain(t.keys()).any(|name| {
        let (old, left, right) = (b.get(name), o.get(name), t.get(name));
        left != old && right != old && left != right
    })
}

/// `name@range` (or berry's `name@npm:range`) is an entry's descriptor.
fn resolves(set: &HashSet<&str>, name: &str, range: &str) -> bool {
    let d = format!("{name}@{range}");
    set.contains(d.as_str()) || set.contains(format!("{name}@npm:{range}").as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "# THIS IS AN AUTOGENERATED FILE. DO NOT EDIT THIS FILE DIRECTLY.\n# yarn lockfile v1\n\n\n";

    fn v1(entries: &[&str]) -> String {
        format!("{HEAD}{}", entries.join("\n"))
    }

    const A: &str = "a@^1.0.0:\n  version \"1.0.0\"\n  resolved \"https://r/a-1.0.0.tgz\"\n  dependencies:\n    b \"^2.0.0\"\n";
    const B: &str = "b@^2.0.0:\n  version \"2.0.0\"\n  resolved \"https://r/b-2.0.0.tgz\"\n";
    const C: &str = "\"@s/c@^3.0.0\":\n  version \"3.0.0\"\n";
    const D: &str = "d@^1.0.0:\n  version \"1.0.0\"\n";

    #[test]
    fn v1_parallel_additions() {
        let base = v1(&[A, B]);
        let ours = v1(&[C, A, B]);
        let theirs = v1(&[A, B, D]);
        let want = v1(&[C, A, B, D]);
        assert_eq!(
            merge(&base, &ours, &theirs),
            Structured::Clean(want.clone())
        );
        assert_eq!(merge(&base, &theirs, &ours), Structured::Clean(want));
    }

    #[test]
    fn v1_dependency_removal_conflicts_with_range_change() {
        let ours = A;
        let base = format!("{ours}    d \"^1.0.0\"\n");
        let theirs = base.replace("^1.0.0\"", "^2.0.0\"");
        let lock = |a: &str| v1(&[a, B, D, "d@^2.0.0:\n  version \"2.0.0\"\n"]);
        assert_eq!(
            merge(&lock(&base), &lock(ours), &lock(&theirs)).clash_key(),
            Some("a")
        );
    }

    #[test]
    fn v1_conflicts() {
        let base = v1(&[A, B]);
        // Same descriptor, different version.
        let ours = v1(&[A, B, D]);
        let theirs = v1(&[A, B, &D.replace("1.0.0\"", "1.0.1\"")]);
        assert!(merge(&base, &ours, &theirs).is_conflict());
        // Ours removed `b`, theirs added `d` that needs it.
        let ours = v1(&[&A.replace("  dependencies:\n    b \"^2.0.0\"\n", "")]);
        let theirs = v1(&[
            A,
            B,
            "d@^1.0.0:\n  version \"1.0.0\"\n  dependencies:\n    b \"^2.0.0\"\n",
        ]);
        assert_eq!(merge(&base, &ours, &theirs).clash_key(), Some("d"));
        // Ours folded `b@^2.1.0` into b's entry; theirs added it alone.
        let ours = v1(&[A, &B.replace("b@^2.0.0:", "b@^2.0.0, b@^2.1.0:")]);
        let theirs = v1(&[A, B, "b@^2.1.0:\n  version \"2.1.0\"\n"]);
        assert!(merge(&base, &ours, &theirs).is_conflict());
    }

    #[test]
    fn berry_parallel_additions_and_metadata() {
        let head = "# This file is generated by running \"yarn install\" inside your project.\n# Manual changes might be lost - proceed with caution!\n\n";
        let meta = "__metadata:\n  version: 8\n  cacheKey: 10c0\n";
        let a = "\"a@npm:^1.0.0\":\n  version: 1.0.0\n  resolution: \"a@npm:1.0.0\"\n  dependencies:\n    b: \"npm:^2.0.0\"\n  checksum: 10c0/aa\n  languageName: node\n  linkType: hard\n";
        let b = "\"b@npm:^2.0.0\":\n  version: 2.0.0\n  resolution: \"b@npm:2.0.0\"\n  languageName: node\n  linkType: hard\n";
        let c = "\"c@npm:^1.0.0\":\n  version: 1.0.0\n  resolution: \"c@npm:1.0.0\"\n  languageName: node\n  linkType: hard\n";
        let app = |deps: &str| {
            format!("\"app@workspace:.\":\n  version: 0.0.0-use.local\n  resolution: \"app@workspace:.\"\n  dependencies:\n{deps}  languageName: unknown\n  linkType: soft\n")
        };
        let doc = |entries: &[&str]| format!("{head}{}", entries.join("\n"));
        let base = doc(&[meta, a, &app("    a: \"npm:^1.0.0\"\n")]);
        let ours = doc(&[
            meta,
            a,
            &app("    a: \"npm:^1.0.0\"\n    b: \"npm:^2.0.0\"\n"),
            b,
        ]);
        let theirs = doc(&[meta, a, &app("    a: \"npm:^1.0.0\"\n"), c]);
        let want = doc(&[
            meta,
            a,
            &app("    a: \"npm:^1.0.0\"\n    b: \"npm:^2.0.0\"\n"),
            b,
            c,
        ]);
        assert_eq!(merge(&base, &ours, &theirs), Structured::Clean(want));
        // `__metadata` changed on both sides.
        let theirs = theirs.replace("cacheKey: 10c0", "cacheKey: 9");
        let ours = ours.replace("version: 8", "version: 9");
        assert_eq!(merge(&base, &ours, &theirs).clash_key(), Some("__metadata"));
    }

    #[test]
    fn unsupported_inputs() {
        let base = v1(&[A, B]);
        for bad in [
            v1(&[B, A]),                                               // unsorted
            v1(&[A, &B.replace("b@^2.0.0:", "a@^1.0.0, b@^2.0.0:")]),  // descriptor twice
            base.replace("\n\nb@", "\n\n\nb@"),                        // two blank lines
            base.replace("  version \"2.0.0\"", " version \"2.0.0\""), // odd indent
            base.trim_end().to_string(),
            base.replace('\n', "\r\n"),
            HEAD.to_string(),
        ] {
            assert_eq!(merge(&base, &bad, &base), Structured::Unsupported, "{bad}");
        }
    }

    #[test]
    fn dependency_lines() {
        let e = "x@1:\n  version \"1\"\n  dependencies:\n    \"@s/y\" \"^1\"\n    z \"2\"\n  optionalDependencies:\n    w: npm:^3\n  peerDependencies:\n    p \"1\"\n";
        let got: Vec<_> = deps(e).collect();
        assert_eq!(got, vec![("@s/y", "^1"), ("z", "2"), ("w", "npm:^3")]);
    }
}
