//! 3-way merge of `go.sum`.
//!
//! Every line is `<module> <version>[/go.mod] <hash>`. The key is the module
//! and version (with its `/go.mod` suffix); the hash is the value. Lines are
//! merged as a keyed set: added by either side, kept; removed by either side
//! (and not changed by the other), removed; the same key with a different
//! hash on the two sides is a [`Structured::Conflict`]. The result is written
//! in the order `go mod tidy` writes (`module.Sort`: module path, then
//! semantic version, then the `/go.mod` suffix).
//!
//! Anything unexpected is [`Structured::Unsupported`]: a line that is not
//! three fields, an invalid semantic version, a key listed twice, a version
//! whose lines are not already in Go's order, or a missing final newline.

use super::Structured;
use std::cmp::Ordering;
use std::collections::HashMap;

/// One `go.sum` line, split.
#[derive(Clone, Copy)]
struct Line<'a> {
    path: &'a str,
    /// The version without any `/go.mod` suffix.
    version: &'a str,
    /// `""` or `"/go.mod"`.
    file: &'a str,
    /// The whole line, without its newline.
    text: &'a str,
}

impl<'a> Line<'a> {
    fn key(&self) -> Key<'a> {
        (self.path, self.version, self.file)
    }
}

/// Merge three versions of a `go.sum` file. See the module docs.
pub fn merge(base: &str, ours: &str, theirs: &str) -> Structured {
    let (Some(b), Some(o), Some(t)) = (parse(base), parse(ours), parse(theirs)) else {
        return Structured::Unsupported;
    };
    let (bm, om, tm) = (keyed(&b), keyed(&o), keyed(&t));

    let mut out: Vec<Line<'_>> = Vec::with_capacity(o.len().max(t.len()));
    let keys = o
        .iter()
        .chain(t.iter().filter(|l| !om.contains_key(&l.key())));
    for line in keys {
        let k = line.key();
        let (bv, ov, tv) = (bm.get(&k), om.get(&k), tm.get(&k));
        let merged = if ov == tv || tv == bv {
            ov
        } else if ov == bv {
            tv
        } else {
            return Structured::conflict_on(&format!("{}@{}", line.path, line.version));
        };
        if let Some(text) = merged {
            out.push(Line { text, ..*line });
        }
    }
    out.sort_by(go_order);
    // Distinct raw keys can tie in Go order (v1 and v1.0.0). Such a
    // result would fail the strict ordering check in parse.
    if out
        .windows(2)
        .any(|w| go_order(&w[0], &w[1]) == Ordering::Equal)
    {
        return Structured::Unsupported;
    }
    let mut text = String::with_capacity(ours.len() + theirs.len() / 4);
    for l in &out {
        text.push_str(l.text);
        text.push('\n');
    }
    Structured::Clean(text)
}

type Key<'a> = (&'a str, &'a str, &'a str);

fn keyed<'a>(lines: &[Line<'a>]) -> HashMap<Key<'a>, &'a str> {
    lines.iter().map(|l| (l.key(), l.text)).collect()
}

/// Split a `go.sum` into lines; `None` unless every line is understood, no
/// key repeats and the lines are already in Go's order.
fn parse(text: &str) -> Option<Vec<Line<'_>>> {
    if text.is_empty() {
        return Some(Vec::new());
    }
    let body = text.strip_suffix('\n')?;
    let mut lines = Vec::with_capacity(body.len() / 80 + 1);
    for raw in body.split('\n') {
        let mut fields = raw.split(' ');
        let (Some(path), Some(v), Some(hash), None) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            return None;
        };
        if path.is_empty() || hash.is_empty() || raw.contains(['\t', '\r']) {
            return None;
        }
        let (version, file) = match v.find('/') {
            Some(i) => v.split_at(i),
            None => (v, ""),
        };
        if !matches!(file, "" | "/go.mod") {
            return None;
        }
        semver(version)?;
        lines.push(Line {
            path,
            version,
            file,
            text: raw,
        });
    }
    if lines
        .windows(2)
        .any(|w| go_order(&w[0], &w[1]) != Ordering::Less)
    {
        return None;
    }
    Some(lines)
}

/// Go's `module.Sort` order for `go.sum` lines.
fn go_order(a: &Line<'_>, b: &Line<'_>) -> Ordering {
    a.path
        .cmp(b.path)
        .then_with(|| {
            if a.version == b.version {
                Ordering::Equal
            } else {
                compare_semver(a.version, b.version)
            }
        })
        .then_with(|| a.file.cmp(b.file))
}

/// A parsed semantic version: major, minor, patch, prerelease identifiers.
struct Semver<'a> {
    nums: [&'a str; 3],
    pre: Option<&'a str>,
}

/// Parse a Go semantic version (`v1.2.3`, `v1.2.3-pre.1`, `v2.0.0+incompatible`;
/// Go's shorthands `v1` and `v1.2` too). `None` if invalid.
fn semver(v: &str) -> Option<Semver<'_>> {
    let rest = v.strip_prefix('v')?;
    let (rest, _build) = match rest.split_once('+') {
        Some((r, b)) => (r, Some(ident_list(b, false)?)),
        None => (rest, None),
    };
    let (core, pre) = match rest.split_once('-') {
        Some((c, p)) => (c, Some(ident_list(p, true)?)),
        None => (rest, None),
    };
    let mut parts = core.split('.');
    let mut nums = ["0"; 3];
    for (i, slot) in nums.iter_mut().enumerate() {
        match parts.next() {
            Some(n) => *slot = number(n)?,
            // `v1` and `v1.2` only without prerelease or build.
            None if i > 0 && pre.is_none() && _build.is_none() => break,
            None => return None,
        }
    }
    if parts.next().is_some() {
        return None;
    }
    Some(Semver { nums, pre })
}

/// A numeric identifier with no leading zero.
fn number(n: &str) -> Option<&str> {
    let ok =
        !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()) && (n == "0" || !n.starts_with('0'));
    ok.then_some(n)
}

/// Dot-separated identifiers (`[0-9A-Za-z-]+`); numeric prerelease
/// identifiers must not have leading zeros.
fn ident_list(s: &str, pre: bool) -> Option<&str> {
    for id in s.split('.') {
        if id.is_empty() || !id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-') {
            return None;
        }
        if pre && id.bytes().all(|c| c.is_ascii_digit()) && number(id).is_none() {
            return None;
        }
    }
    Some(s)
}

/// Compare two npm-style semvers (`1.2.3`, `1.2.3-beta.1`, no `v`, all
/// three numbers required); `None` unless both are valid.
pub(super) fn compare_npm_semver(a: &str, b: &str) -> Option<Ordering> {
    let full = |v: &str| {
        let core = v.split(['-', '+']).next().unwrap_or("");
        core.split('.').count() == 3 && !v.starts_with('v')
    };
    if !full(a) || !full(b) {
        return None;
    }
    let (va, vb) = (format!("v{a}"), format!("v{b}"));
    semver(&va)?;
    semver(&vb)?;
    Some(compare_semver(&va, &vb))
}

/// Numeric strings without leading zeros: shorter is smaller.
fn cmp_num(a: &str, b: &str) -> Ordering {
    a.len().cmp(&b.len()).then_with(|| a.cmp(b))
}

/// Whether `v` is a valid Go semantic version (shared with `go_mod`).
pub(super) fn valid_version(v: &str) -> bool {
    semver(v).is_some()
}

/// `golang.org/x/mod/semver.Compare` for two valid versions.
pub(super) fn compare_semver(a: &str, b: &str) -> Ordering {
    let (Some(x), Some(y)) = (semver(a), semver(b)) else {
        // Unreachable: parse() checked every version.
        return Ordering::Equal;
    };
    for i in 0..3 {
        let c = cmp_num(x.nums[i], y.nums[i]);
        if c != Ordering::Equal {
            return c;
        }
    }
    match (x.pre, y.pre) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(p), Some(q)) => {
            let mut pi = p.split('.');
            let mut qi = q.split('.');
            loop {
                match (pi.next(), qi.next()) {
                    (None, None) => return Ordering::Equal,
                    (None, Some(_)) => return Ordering::Less,
                    (Some(_), None) => return Ordering::Greater,
                    (Some(u), Some(w)) => {
                        let un = u.bytes().all(|c| c.is_ascii_digit());
                        let wn = w.bytes().all(|c| c.is_ascii_digit());
                        let c = match (un, wn) {
                            (true, true) => cmp_num(u, w),
                            (true, false) => Ordering::Less,
                            (false, true) => Ordering::Greater,
                            (false, false) => u.cmp(w),
                        };
                        if c != Ordering::Equal {
                            return c;
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equivalent_versions_never_merge_clean() {
        for (a, b) in [
            ("v1.0.0", "v1"),
            ("v1.2.0", "v1.2"),
            ("v2.0.0+incompatible", "v2.0.0+meta"),
        ] {
            let original = format!("m {a} h1:1=\n");
            let changed = format!("m {a} h1:0=\n");
            let renamed = format!("m {b} h1:1=\n");
            for (ours, theirs) in [(&changed, &renamed), (&renamed, &changed)] {
                assert_eq!(merge("", ours, theirs), Structured::Unsupported);
                assert!(merge(&original, ours, theirs).is_conflict());
            }
        }
    }

    const BASE: &str = "\
github.com/a/x v1.0.0 h1:AAA=
github.com/a/x v1.0.0/go.mod h1:AAM=
github.com/c/z v0.1.0 h1:CCC=
github.com/c/z v0.1.0/go.mod h1:CCM=
";

    #[test]
    fn parallel_additions_merge_in_go_order() {
        let ours = "\
github.com/a/x v1.0.0 h1:AAA=
github.com/a/x v1.0.0/go.mod h1:AAM=
github.com/a/x v1.2.0 h1:A12=
github.com/a/x v1.2.0/go.mod h1:A1M=
github.com/c/z v0.1.0 h1:CCC=
github.com/c/z v0.1.0/go.mod h1:CCM=
";
        let theirs = "\
github.com/a/x v1.0.0 h1:AAA=
github.com/a/x v1.0.0/go.mod h1:AAM=
github.com/a/x v1.10.0/go.mod h1:A10=
github.com/b/y v0.0.0-20200101000000-abcdef123456 h1:BBB=
github.com/c/z v0.1.0/go.mod h1:CCM=
";
        // theirs removed `c/z v0.1.0` (the module line), ours kept it unchanged.
        let want = "\
github.com/a/x v1.0.0 h1:AAA=
github.com/a/x v1.0.0/go.mod h1:AAM=
github.com/a/x v1.2.0 h1:A12=
github.com/a/x v1.2.0/go.mod h1:A1M=
github.com/a/x v1.10.0/go.mod h1:A10=
github.com/b/y v0.0.0-20200101000000-abcdef123456 h1:BBB=
github.com/c/z v0.1.0/go.mod h1:CCM=
";
        assert_eq!(merge(BASE, ours, theirs), Structured::Clean(want.into()));
        assert_eq!(merge(BASE, theirs, ours), Structured::Clean(want.into()));
    }

    #[test]
    fn same_key_different_hash_conflicts() {
        let add = |h: &str| format!("{BASE}github.com/d/w v1.0.0 h1:{h}=\n");
        assert!(merge(BASE, &add("X"), &add("Y")).is_conflict());
        let ours = BASE.replace("h1:AAA=", "h1:NEW=");
        let theirs = BASE.replace("h1:AAA=", "h1:OTHER=");
        assert!(merge(BASE, &ours, &theirs).is_conflict());
        // Changed on one side, removed on the other.
        let removed = BASE.replace("github.com/a/x v1.0.0 h1:AAA=\n", "");
        assert!(merge(BASE, &ours, &removed).is_conflict());
        // Same addition on both sides is fine.
        assert_eq!(
            merge(BASE, &add("X"), &add("X")),
            Structured::Clean(add("X"))
        );
    }

    #[test]
    fn unsupported_inputs() {
        for bad in [
            "github.com/a/x v1.0.0 h1:AAA=",       // no final newline
            "github.com/a/x v1.0.0\n",             // two fields
            "github.com/a/x v1.0.0 h1:A= extra\n", // four fields
            "github.com/a/x 1.0.0 h1:A=\n",        // no v
            "github.com/a/x v1.0.0/foo h1:A=\n",   // odd suffix
            "github.com/a/x v1.0.0 h1:A=\ngithub.com/a/x v1.0.0 h1:B=\n", // duplicate key
            "github.com/b/x v1.0.0 h1:A=\ngithub.com/a/x v1.0.0 h1:B=\n", // unsorted
            "github.com/a/x v1.10.0 h1:A=\ngithub.com/a/x v1.9.0 h1:B=\n", // unsorted semver
            "github.com/a/x v01.0.0 h1:A=\n",      // leading zero
            "\n",                                  // blank line
        ] {
            assert_eq!(merge(BASE, bad, BASE), Structured::Unsupported, "{bad}");
        }
    }

    #[test]
    fn semver_order_matches_go() {
        let ordered = [
            "v0.0.0-20190101000000-aaaaaaaaaaaa",
            "v0.0.0",
            "v0.1.0-alpha",
            "v0.1.0-alpha.1",
            "v0.1.0-alpha.beta",
            "v0.1.0-beta.2",
            "v0.1.0-beta.11",
            "v0.1.0-rc.1",
            "v0.1.0",
            "v1.2.0",
            "v1.10.0",
            "v2.0.0+incompatible",
            "v10.0.0",
        ];
        for w in ordered.windows(2) {
            assert_eq!(compare_semver(w[0], w[1]), Ordering::Less, "{w:?}");
            assert_eq!(compare_semver(w[1], w[0]), Ordering::Greater, "{w:?}");
        }
        assert_eq!(compare_semver("v1", "v1.0.0"), Ordering::Equal);
        for bad in ["1.0.0", "v1.0.0.0", "v1.0.0-", "v1.0.0-01", "v1-pre", "v"] {
            assert!(semver(bad).is_none(), "{bad}");
        }
    }
}
