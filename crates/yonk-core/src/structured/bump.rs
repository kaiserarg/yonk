//! The shared rule for one value (a dependency's version, a package's own
//! version, a `rev:` or `uses:` pin) bumped differently on both sides.
//!
//! Renovate, Dependabot and release merges bump the same dependency on two
//! branches; the benchmark found that the human merge keeps the higher
//! version in almost every such case (494 of 500 in `package.json` files of
//! express and nest). [`pick_higher`] is that rule, written once for every
//! structured driver: it names the side whose value is the higher version,
//! or returns `None`, and the caller then keeps the conflict.
//!
//! The rule is deliberately narrow. It answers only when all three values
//! parse in the same [`Scheme`], ours and theirs carry the same operator
//! prefix (`^`, `~`, `>=`, `==`, `v`, ...), both sides are strictly higher
//! than base (a downgrade on either side is a deliberate choice that needs
//! a person) and the two sides are different versions. Anything else,
//! including two spellings of the same version (`1.0` and `1.0.0`), is left
//! to the caller as a conflict. Parsing borrows from the input and never
//! allocates or panics.
//!
//! Taking the higher version is a policy, not a fact: the merge driver reads
//! `merge.yonk.bumps` ([`BumpPolicy`]) and runs the structured merge inside
//! [`super::with_bump_policy`], which sets the policy for this thread and
//! collects every bump a driver resolved ([`ResolvedBump`], recorded with
//! `record`) so the driver can report them. Outside that scope the policy
//! is [`BumpPolicy::Higher`] and nothing is recorded.
//!
//! # An exact pin against a caret or tilde range
//!
//! [`pick_higher_npm_range`] widens the rule by one case: an exact pin on
//! one side and a `^`/`~` range on the other (`1.0.3` against `^2.0.0`, as
//! when a major upgrade moves a pin to a range). It lives here, next to
//! [`pick_higher`], so that every driver decides about it in one place;
//! but it is opt-in, because what a bare version means differs by
//! ecosystem. In npm (and Composer) a bare `1.0.3` is an exact pin; in a
//! `Cargo.toml` it is already a caret requirement, and only `=1.0.3` pins.
//! A driver may call it only where those npm meanings hold.
//!
//! Decision (yonk-glha), driver by driver:
//!
//! | Driver | Values bumped | Pin against range |
//! |---|---|---|
//! | `package.json` dependencies | npm ranges (`^`, `~`, `=`, bare) | resolved, [`pick_higher_npm_range`] |
//! | `package.json` own `version` | one exact semver | conflict: a range there is malformed |
//! | `package-lock.json`, `bun.lock` project version | one exact semver | conflict (plain semver only) |
//! | `Cargo.lock`, `uv.lock`, `poetry.lock` | resolved exact versions | conflict: no operators in a lockfile |
//! | `requirements*.txt` | `==` pins only (PEP 440) | conflict: `~=` and others are not pins, the merge defers |
//! | `.pre-commit-config.yaml` `rev:` | tags; `v` is spelling, not a range | conflict |
//! | `go.mod`, `pom.xml`, `*.csproj` | no bump rule (two versions conflict) | conflict |
//!
//! So today only `package.json` dependencies use it. A future driver for a
//! manifest with npm-style ranges (`composer.json`) can call it as is; one
//! for `Cargo.toml` must not, since a bare version there is a range. A caret
//! against a tilde, or an open range (`>=`, `>`) against anything else,
//! stays a conflict everywhere: the rule only ever answers when one side is
//! an exact pin, and when unsure the caller keeps the conflict.

use std::cell::RefCell;
use std::cmp::Ordering;

/// Which side of a merge holds the value to keep.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    Ours,
    Theirs,
}

/// How a version string is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scheme {
    /// An npm range with one comparator: `1.2.3`, `=1.2.3`, `^1.2.3`,
    /// `~1.2.3`, `>=1.2.3` or `>1.2.3`, with an optional pre-release
    /// (`5.0.0-beta.3`) and build metadata. All three numbers are required.
    Semver,
    /// A PEP 440 version with an optional `==`, `===`, `>=`, `~=` or `>`
    /// operator: `==1.2.3`, `>=1.2`, `1!2.0`, `1.0rc1`, `1.0.post2`,
    /// `1.0.dev3`. Local versions (`+local`) and wildcards are not accepted.
    Pep440,
    /// A release tag or pin: `v1.2.3`, `1.2`, `v4`, `v1.2.3-rc.1`. The
    /// operator is the `v` prefix, so `v1.2` and `1.3` never mix.
    Tag,
}

/// What a structured driver does with a value bumped on both sides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum BumpPolicy {
    /// Take the higher version when [`pick_higher`] can tell.
    #[default]
    Higher,
    /// Always keep the conflict.
    Conflict,
}

/// One value bumped on both sides that a structured merge resolved by
/// taking the higher version.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ResolvedBump {
    /// What was bumped, as the format names it: a dotted JSON path
    /// (`dependencies.express`, `version`), a package name (`Cargo.lock`,
    /// `uv.lock`, requirements files) or a repo URL (`.pre-commit-config.yaml`).
    pub key: String,
    /// Ours' value.
    pub ours: String,
    /// Theirs' value.
    pub theirs: String,
    /// The side whose (higher) value was kept.
    pub taken: Side,
}

impl ResolvedBump {
    /// The value that was kept.
    pub fn taken_value(&self) -> &str {
        match self.taken {
            Side::Ours => &self.ours,
            Side::Theirs => &self.theirs,
        }
    }
}

/// This thread's policy and, when collecting, the bumps resolved so far.
#[derive(Default)]
pub(super) struct Scope {
    pub(super) policy: BumpPolicy,
    pub(super) resolved: Option<Vec<ResolvedBump>>,
}

thread_local! {
    pub(super) static SCOPE: RefCell<Scope> = RefCell::new(Scope::default());
}

/// The bump policy in force on this thread ([`BumpPolicy::Higher`] outside
/// [`super::with_bump_policy`]).
pub fn policy() -> BumpPolicy {
    SCOPE.with(|s| s.borrow().policy)
}

/// Note that a driver resolved the bump of `key` by keeping `taken`'s
/// value. Does nothing unless [`super::with_bump_policy`] is collecting.
pub(crate) fn record(key: &str, ours: &str, theirs: &str, taken: Side) {
    SCOPE.with(|s| {
        if let Some(v) = s.borrow_mut().resolved.as_mut() {
            v.push(ResolvedBump {
                key: key.to_owned(),
                ours: ours.to_owned(),
                theirs: theirs.to_owned(),
                taken,
            });
        }
    });
}

/// The side whose value is the higher version, when both sides bumped a
/// value away from `base` to two different, strictly higher versions in the
/// same scheme and with the same operator. `None` otherwise, and always
/// under [`BumpPolicy::Conflict`]: the caller keeps the conflict.
pub fn pick_higher(base: &str, ours: &str, theirs: &str, scheme: Scheme) -> Option<Side> {
    if ours == theirs || policy() == BumpPolicy::Conflict {
        return None;
    }
    match scheme {
        Scheme::Semver => pick(base, ours, theirs, semver_parts, cmp_semver),
        Scheme::Pep440 => pick(base, ours, theirs, pep440_parts, cmp_pep440),
        Scheme::Tag => pick(base, ours, theirs, tag_parts, cmp_tag),
    }
}

/// [`pick_higher`] for one scheme: each value is parsed once.
fn pick<'a, V>(
    base: &'a str,
    ours: &'a str,
    theirs: &'a str,
    parts: fn(&'a str) -> Option<(&'a str, V)>,
    cmp: fn(&V, &V) -> Ordering,
) -> Option<Side> {
    let (_, b) = parts(base)?;
    let (oo, o) = parts(ours)?;
    let (to, t) = parts(theirs)?;
    if oo != to || cmp(&o, &b) != Ordering::Greater || cmp(&t, &b) != Ordering::Greater {
        return None;
    }
    match cmp(&o, &t) {
        Ordering::Greater => Some(Side::Ours),
        Ordering::Less => Some(Side::Theirs),
        Ordering::Equal => None,
    }
}

/// [`pick_higher`] in [`Scheme::Semver`], plus one case for npm-style
/// dependency ranges: an exact pin (`1.0.3`, `=1.0.3`) on one side and a
/// caret or tilde range (`^2.0.0`, `~2.0.0`) on the other. The bare
/// versions are compared by the same rule (both strictly above base's bare
/// version, and different), and the winner is kept with its own operator
/// (express merged `merge-descriptors` `1.0.3` and `^2.0.0` as `^2.0.0`).
/// A caret against a tilde, or an open range (`>=`, `>`) on any side,
/// still returns `None`. See the module docs for which drivers use it.
pub fn pick_higher_npm_range(base: &str, ours: &str, theirs: &str) -> Option<Side> {
    if let Some(side) = pick_higher(base, ours, theirs, Scheme::Semver) {
        return Some(side);
    }
    let (oo, ov) = split_npm_pin(ours)?;
    let (to, tv) = split_npm_pin(theirs)?;
    let pinned = |op: &str| op.is_empty() || op == "=";
    if oo == to || !(pinned(oo) || pinned(to)) {
        return None;
    }
    let (_, bv) = split_npm_pin(base)?;
    pick_higher(bv, ov, tv, Scheme::Semver)
}

/// Whether `new` raises the npm dependency range `base`: both parse in
/// [`Scheme::Semver`] with the same operator, or one is an exact pin and the
/// other a `^`/`~` range (as in [`pick_higher_npm_range`]), and `new`'s
/// version is strictly higher. `false` for anything else (a downgrade, the
/// same version, a caret against a tilde, `workspace:*`, a git URL).
/// `package.json` uses it for a dependency removed on one side and bumped
/// on the other (decision yonk-gs11, see [`super::json`]).
pub fn npm_range_raised(base: &str, new: &str) -> bool {
    let higher = |b: &str, n: &str| match (semver_parts(b), semver_parts(n)) {
        (Some((_, b)), Some((_, n))) => cmp_semver(&n, &b) == Ordering::Greater,
        _ => false,
    };
    if let (Some((bo, _)), Some((no, _))) = (semver_parts(base), semver_parts(new)) {
        if bo == no {
            return higher(base, new);
        }
    }
    let (Some((bo, bv)), Some((no, nv))) = (split_npm_pin(base), split_npm_pin(new)) else {
        return false;
    };
    let pinned = |op: &str| op.is_empty() || op == "=";
    bo != no && (pinned(bo) || pinned(no)) && higher(bv, nv)
}

/// Split a leading `^`, `~` or `=` off an npm version; `None` for any other
/// operator, so open ranges never take part in [`pick_higher_npm_range`].
fn split_npm_pin(s: &str) -> Option<(&str, &str)> {
    let n = usize::from(s.starts_with(['^', '~', '=']));
    let (op, rest) = s.split_at(n);
    (!rest.starts_with(['<', '>', '=', '^', '~'])).then_some((op, rest))
}

/// Compare two values in one scheme, ignoring their operators; `None`
/// unless both parse.
#[cfg(test)]
fn order_of(a: &str, b: &str, scheme: Scheme) -> Option<Ordering> {
    fn go<'a, V>(
        a: &'a str,
        b: &'a str,
        parts: fn(&'a str) -> Option<(&'a str, V)>,
        cmp: fn(&V, &V) -> Ordering,
    ) -> Option<Ordering> {
        Some(cmp(&parts(a)?.1, &parts(b)?.1))
    }
    match scheme {
        Scheme::Semver => go(a, b, semver_parts, cmp_semver),
        Scheme::Pep440 => go(a, b, pep440_parts, cmp_pep440),
        Scheme::Tag => go(a, b, tag_parts, cmp_tag),
    }
}

/// Split the longest of `ops` off the front of `s`.
fn split_op<'a>(s: &'a str, ops: &[&'static str]) -> (&'a str, &'a str) {
    for op in ops {
        if let Some(rest) = s.strip_prefix(op) {
            return (&s[..op.len()], rest);
        }
    }
    (&s[..0], s)
}

/// A decimal number of ASCII digits that fits a `u64`.
fn num(s: &str) -> Option<u64> {
    if s.is_empty() || !s.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// A semver number: no leading zeros.
fn semver_num(s: &str) -> Option<u64> {
    if s.len() > 1 && s.starts_with('0') {
        return None;
    }
    num(s)
}

/// Dot-separated semver pre-release identifiers: non-empty, alphanumerics
/// and `-`, numeric ones without leading zeros.
fn valid_pre(pre: &str) -> bool {
    pre.split('.').all(|id| {
        !id.is_empty()
            && id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
            && (!id.bytes().all(|c| c.is_ascii_digit()) || semver_num(id).is_some())
    })
}

/// Semver pre-release precedence: a release is above any pre-release;
/// identifiers compare numerically when numeric, numeric below alphanumeric,
/// and a shorter list below a longer one that starts with it.
fn cmp_pre(a: Option<&str>, b: Option<&str>) -> Ordering {
    match (a, b) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(p), Some(q)) => {
            let (mut pi, mut qi) = (p.split('.'), q.split('.'));
            loop {
                let c = match (pi.next(), qi.next()) {
                    (None, None) => return Ordering::Equal,
                    (None, Some(_)) => return Ordering::Less,
                    (Some(_), None) => return Ordering::Greater,
                    (Some(u), Some(w)) => match (num(u), num(w)) {
                        (Some(x), Some(y)) => x.cmp(&y),
                        (Some(_), None) => Ordering::Less,
                        (None, Some(_)) => Ordering::Greater,
                        (None, None) => u.cmp(w),
                    },
                };
                if c != Ordering::Equal {
                    return c;
                }
            }
        }
    }
}

/// Split `-pre` and `+build` off a version core; `None` when either is
/// malformed. Build metadata is checked and dropped.
fn split_pre_build(s: &str) -> Option<(&str, Option<&str>)> {
    let (rest, build) = match s.split_once('+') {
        Some((r, b)) => (r, Some(b)),
        None => (s, None),
    };
    if let Some(b) = build {
        if b.is_empty()
            || !b.split('.').all(|id| {
                !id.is_empty() && id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
            })
        {
            return None;
        }
    }
    match rest.split_once('-') {
        Some((core, pre)) => valid_pre(pre).then_some((core, Some(pre))),
        None => Some((rest, None)),
    }
}

struct Semver<'a> {
    nums: [u64; 3],
    pre: Option<&'a str>,
}

fn semver_parts(s: &str) -> Option<(&str, Semver<'_>)> {
    let (op, rest) = split_op(s, &[">=", ">", "^", "~", "="]);
    let (core, pre) = split_pre_build(rest)?;
    let mut it = core.split('.');
    let mut nums = [0u64; 3];
    for n in &mut nums {
        *n = semver_num(it.next()?)?;
    }
    if it.next().is_some() {
        return None;
    }
    Some((op, Semver { nums, pre }))
}

fn cmp_semver(a: &Semver<'_>, b: &Semver<'_>) -> Ordering {
    a.nums.cmp(&b.nums).then_with(|| cmp_pre(a.pre, b.pre))
}

/// Dot-separated release numbers, compared as if the shorter were padded
/// with zeros (`1.2` == `1.2.0`). Both have been validated by [`release`].
fn cmp_release(a: &str, b: &str) -> Ordering {
    let (mut ai, mut bi) = (a.split('.'), b.split('.'));
    loop {
        let (x, y) = match (ai.next(), bi.next()) {
            (None, None) => return Ordering::Equal,
            (x, y) => (x.and_then(num).unwrap_or(0), y.and_then(num).unwrap_or(0)),
        };
        if x != y {
            return x.cmp(&y);
        }
    }
}

/// Whether `s` is one or more dot-separated `u64` numbers.
fn release(s: &str) -> bool {
    s.split('.').all(|n| num(n).is_some())
}

struct Tag<'a> {
    release: &'a str,
    pre: Option<&'a str>,
}

fn tag_parts(s: &str) -> Option<(&str, Tag<'_>)> {
    let (op, rest) = split_op(s, &["v"]);
    let (core, pre) = split_pre_build(rest)?;
    if !release(core) {
        return None;
    }
    Some((op, Tag { release: core, pre }))
}

fn cmp_tag(a: &Tag<'_>, b: &Tag<'_>) -> Ordering {
    cmp_release(a.release, b.release).then_with(|| cmp_pre(a.pre, b.pre))
}

/// A parsed PEP 440 version. `pre` is `(phase, n)` with `a` < `b` < `rc`.
struct Pep440<'a> {
    epoch: u64,
    release: &'a str,
    pre: Option<(u8, u64)>,
    post: Option<u64>,
    dev: Option<u64>,
}

/// Strip an optional `.`, `-` or `_` separator.
fn strip_sep(s: &str) -> &str {
    s.strip_prefix(['.', '-', '_']).unwrap_or(s)
}

/// Strip one of `words` (any case) and an optional separator and number
/// (implicitly 0). Returns the number and the rest.
fn strip_label<'a>(s: &'a str, words: &[&str]) -> Option<(u64, &'a str)> {
    let t = strip_sep(s);
    let word = words.iter().find(|w| {
        t.len() >= w.len() && t.as_bytes()[..w.len()].eq_ignore_ascii_case(w.as_bytes())
    })?;
    let t = &t[word.len()..];
    let u = strip_sep(t);
    let digits = u.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        // A separator with no number after it belongs to the next label.
        return Some((0, t));
    }
    Some((num(&u[..digits])?, &u[digits..]))
}

fn pep440_parts(s: &str) -> Option<(&str, Pep440<'_>)> {
    let (op, rest) = split_op(s, &["===", "==", ">=", "~=", ">"]);
    let (epoch, rest) = match rest.split_once('!') {
        Some((e, r)) => (num(e)?, r),
        None => (0, rest),
    };
    let rel_len = rest
        .bytes()
        .take_while(|c| c.is_ascii_digit() || *c == b'.')
        .count();
    let mut release_str = &rest[..rel_len];
    // A trailing `.` belongs to a suffix separator (`1.0.post1`).
    if let Some(r) = release_str.strip_suffix('.') {
        release_str = r;
    }
    if release_str.is_empty() || !release(release_str) {
        return None;
    }
    let mut rest = &rest[release_str.len()..];
    let mut pre = None;
    // Longer spellings first, so `alpha` is not read as `a` + `lpha`.
    for (phase, words) in [
        (0u8, &["alpha", "a"][..]),
        (1, &["beta", "b"][..]),
        (2, &["preview", "pre", "rc", "c"][..]),
    ] {
        if let Some((n, r)) = strip_label(rest, words) {
            pre = Some((phase, n));
            rest = r;
            break;
        }
    }
    let mut post = None;
    if let Some((n, r)) = strip_label(rest, &["post", "rev", "r"]) {
        post = Some(n);
        rest = r;
    }
    let mut dev = None;
    if let Some((n, r)) = strip_label(rest, &["dev"]) {
        dev = Some(n);
        rest = r;
    }
    if !rest.is_empty() {
        return None;
    }
    Some((
        op,
        Pep440 {
            epoch,
            release: release_str,
            pre,
            post,
            dev,
        },
    ))
}

/// PEP 440 ordering: epoch, release, then `.devN` of a plain release below
/// its pre-releases, pre-releases below the release, `.postN` above it, and
/// `.devN` below the same version without it.
fn cmp_pep440(a: &Pep440<'_>, b: &Pep440<'_>) -> Ordering {
    // (rank, phase, n): dev-only release < pre-release < none.
    fn pre_key(v: &Pep440<'_>) -> (u8, u8, u64) {
        match (v.pre, v.post, v.dev) {
            (None, None, Some(_)) => (0, 0, 0),
            (Some((p, n)), _, _) => (1, p, n),
            (None, _, _) => (2, 0, 0),
        }
    }
    // None below any `.postN`.
    let post_key = |v: &Pep440<'_>| v.post.map_or((0, 0), |n| (1, n));
    // Any `.devN` below none.
    let dev_key = |v: &Pep440<'_>| v.dev.map_or((1, 0), |n| (0, n));
    a.epoch
        .cmp(&b.epoch)
        .then_with(|| cmp_release(a.release, b.release))
        .then_with(|| pre_key(a).cmp(&pre_key(b)))
        .then_with(|| post_key(a).cmp(&post_key(b)))
        .then_with(|| dev_key(a).cmp(&dev_key(b)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use Scheme::{Pep440 as P, Semver as S, Tag as T};

    const O: Option<Side> = Some(Side::Ours);
    const H: Option<Side> = Some(Side::Theirs);
    const N: Option<Side> = None;

    #[test]
    fn pick_higher_table() {
        let cases: &[(&str, &str, &str, Scheme, Option<Side>)] = &[
            // Exact, caret and tilde semver.
            ("1.2.3", "1.2.4", "1.3.0", S, H),
            ("1.2.3", "2.0.0", "1.3.0", S, O),
            ("^1.2.3", "^1.4.0", "^1.3.9", S, O),
            ("^4.17.1", "^4.18.2", "^4.21.0", S, H),
            ("~1.2.3", "~1.2.10", "~1.2.9", S, O),
            (">=1.0.0", ">=1.1.0", ">=2.0.0", S, H),
            (">1.0.0", ">1.0.1", ">1.0.2", S, H),
            ("=1.0.0", "=1.0.2", "=1.0.1", S, O),
            ("1.9.0", "1.10.0", "1.9.1", S, O),
            // Pre-releases.
            ("4.20.0", "5.0.0-beta.3", "4.21.0", S, O),
            ("^4.20.0", "^4.21.0", "^5.0.0-beta.3", S, H),
            ("5.0.0-beta.2", "5.0.0-beta.3", "5.0.0-beta.10", S, H),
            ("5.0.0-alpha", "5.0.0-beta", "5.0.0-alpha.1", S, O),
            ("5.0.0-beta.3", "5.0.0", "5.0.0-rc.1", S, O),
            ("1.0.0", "1.0.1+build.5", "1.0.2", S, H),
            // A downgrade on either side keeps the conflict.
            ("^1.2.3", "^1.2.0", "^1.4.0", S, N),
            ("1.2.3", "1.3.0", "1.2.3", S, N),
            ("5.0.0", "5.0.0-rc.1", "5.0.1", S, N),
            // Mixed operators.
            ("^1.2.3", "~1.3.0", "^1.4.0", S, N),
            ("1.2.3", "^1.3.0", "1.4.0", S, N),
            (">=1.0.0", ">=1.1.0", ">1.2.0", S, N),
            // Unparsable values.
            ("^1.0.0", "workspace:*", "^1.1.0", S, N),
            ("^1.0.0", "^1.1.0", "latest", S, N),
            (
                "1.0.0",
                "git+https://github.com/a/b.git#v1.2.0",
                "1.1.0",
                S,
                N,
            ),
            ("^1.0.0", "^1.1", "^1.2.0", S, N),
            ("^1.0.0", "^1.1.0 || ^2.0.0", "^1.2.0", S, N),
            ("^1.0.0", "^01.1.0", "^1.2.0", S, N),
            ("1.0.0", "1.1.x", "1.2.0", S, N),
            ("1.0.0", "", "1.2.0", S, N),
            ("1.0.0", "npm:foo@1.1.0", "1.2.0", S, N),
            // Same value, equal precedence, or no base to compare with.
            ("^1.0.0", "^1.1.0", "^1.1.0", S, N),
            ("1.0.0", "1.1.0+a", "1.1.0+b", S, N),
            ("*", "1.1.0", "1.2.0", S, N),
            // PEP 440 pins.
            ("==2.0.1", "==2.0.3", "==2.1.0", P, H),
            ("==2.0.1", "==3.0", "==2.1.0", P, O),
            (">=1.2", ">=1.3", ">=1.2.5", P, O),
            ("~=1.2", "~=1.4", "~=1.10", P, H),
            ("==1.0", "==1.1rc1", "==1.0.post1", P, O),
            ("==1.0", "==1.1.dev1", "==1.1a1", P, H),
            ("==1.0", "==1.1a2", "==1.1b1", P, H),
            ("==1.0", "==1.0.post2", "==1.0.post10", P, H),
            ("==1.0", "==1!0.5", "==2.0", P, O),
            ("2.0", "2.1", "2.0.1", P, O),
            ("==1.0", "==1.0.0", "==1.0.1", P, N),
            ("==1.0", "==1.1", "==1.1.0", P, N),
            ("==1.0", "==1.1", ">=1.2", P, N),
            ("==1.5", "==1.4", "==1.6", P, N),
            ("==1.0", "==1.1+local", "==1.2", P, N),
            ("==1.0", "==1.1.*", "==1.2", P, N),
            ("<2.0", "<2.1", "<2.2", P, N),
            ("==1.0", "==1.1foo", "==1.2", P, N),
            // v-tags and plain tags.
            ("v1.2.3", "v1.2.4", "v1.3.0", T, H),
            ("v3", "v4", "v5", T, H),
            ("v4.1.0", "v4.2.0", "v4.1.7", T, O),
            ("24.1.0", "24.2.0", "24.1.1", T, O),
            ("v0.6.9", "v0.7.0-rc.1", "v0.6.10", T, O),
            ("v1.2.3", "v1.3.0", "1.4.0", T, N),
            ("v4", "v4.0.0", "v4.0.1", T, N),
            ("v4", "v5", "v5.0", T, N),
            ("v4", "v3", "v5", T, N),
            ("v4", "8e5e7e5ab8b370d6c329ec480221332ada57f0ab", "v5", T, N),
            ("v4", "main", "v5", T, N),
        ];
        assert!(cases.len() >= 30);
        for &(base, ours, theirs, scheme, want) in cases {
            assert_eq!(
                pick_higher(base, ours, theirs, scheme),
                want,
                "{scheme:?}: base {base:?}, ours {ours:?}, theirs {theirs:?}"
            );
            // The rule is symmetric.
            let flipped = want.map(|s| match s {
                Side::Ours => Side::Theirs,
                Side::Theirs => Side::Ours,
            });
            assert_eq!(
                pick_higher(base, theirs, ours, scheme),
                flipped,
                "{scheme:?} flipped: base {base:?}, ours {theirs:?}, theirs {ours:?}"
            );
        }
    }

    #[test]
    fn pick_higher_npm_range_table() {
        let cases: &[(&str, &str, &str, Option<Side>)] = &[
            // An exact pin against a caret or tilde range: the higher bare
            // version wins, with its own operator.
            ("1.0.1", "1.0.3", "^2.0.0", H),
            ("1.0.1", "=1.0.3", "^2.0.0", H),
            ("^1.0.1", "1.0.3", "~1.1.0", H),
            ("1.0.0", "2.0.0", "^1.5.0", O),
            ("~1.0.0", "=1.2.0", "~1.1.0", O),
            ("1.0.0", "^5.0.0-beta.3", "4.20.0", O),
            // Same operator: the plain rule.
            ("^1.0.0", "^1.1.0", "^1.2.0", H),
            ("1.0.0", "1.1.0", "1.2.0", H),
            // Caret against tilde: neither is a pin.
            ("^1.2.3", "^1.3.0", "~1.4.0", N),
            ("1.2.3", "~1.3.0", "^1.4.0", N),
            // Open ranges never take part.
            (">=1.2.3", ">=1.3.0", "1.4.0", N),
            ("1.2.3", ">1.3.0", "^1.4.0", N),
            ("1.2.3", "1.3.0", "<2.0.0", N),
            ("1.2.3", "==1.3.0", "^1.4.0", N),
            // A downgrade, or a side equal to base, by bare version.
            ("^1.2.3", "1.2.0", "^1.4.0", N),
            ("^1.2.3", "1.2.3", "^1.4.0", N),
            ("1.2.3", "^1.2.3", "1.4.0", N),
            // Same bare version under two operators: no higher side.
            ("1.0.0", "1.1.0", "^1.1.0", N),
            // Unparsable.
            ("1.0.0", "1.1", "^1.2.0", N),
            ("1.0.0", "workspace:*", "^1.2.0", N),
            ("latest", "1.1.0", "^1.2.0", N),
            ("1.0.0", "^^1.1.0", "1.2.0", N),
        ];
        for &(base, ours, theirs, want) in cases {
            assert_eq!(
                pick_higher_npm_range(base, ours, theirs),
                want,
                "base {base:?}, ours {ours:?}, theirs {theirs:?}"
            );
            let flipped = want.map(|s| match s {
                Side::Ours => Side::Theirs,
                Side::Theirs => Side::Ours,
            });
            assert_eq!(
                pick_higher_npm_range(base, theirs, ours),
                flipped,
                "flipped: base {base:?}, ours {theirs:?}, theirs {ours:?}"
            );
            // The plain rule never answers where the widened one does not.
            if want.is_none() {
                assert_eq!(pick_higher(base, ours, theirs, Scheme::Semver), None);
            }
        }
    }

    #[test]
    fn npm_range_raised_table() {
        let cases: &[(&str, &str, bool)] = &[
            // Same operator, strictly higher.
            ("1.0.0", "1.0.1", true),
            ("^2.1.0", "^2.3.0", true),
            ("~1.0.0", "~1.0.5", true),
            (">=1.0.0", ">=1.2.0", true),
            ("1.0.0", "5.0.0-beta.3", true),
            // An exact pin against a caret or tilde range, either way.
            ("1.0.3", "^2.0.0", true),
            ("=1.0.3", "~1.1.0", true),
            ("^1.0.0", "1.2.0", true),
            // Not raised: equal, lower, or a pre-release of base.
            ("1.0.0", "1.0.0", false),
            ("^1.2.0", "^1.1.0", false),
            ("1.0.0", "1.0.0-rc.1", false),
            ("1.0.0", "^1.0.0", false),
            ("^1.0.0", "^1.0.0+b", false),
            // Caret against tilde, open ranges against other operators.
            ("^1.0.0", "~1.2.0", false),
            (">=1.0.0", "^1.2.0", false),
            ("1.0.0", ">1.2.0", false),
            // Not a version.
            ("1.0.0", "workspace:*", false),
            ("1.0.0", "github:a/b#v1.2.0", false),
            ("1.0.0", "latest", false),
            ("latest", "1.0.0", false),
            ("1.0.0", "1.2", false),
            ("1.0.0", "", false),
        ];
        for &(base, new, want) in cases {
            assert_eq!(npm_range_raised(base, new), want, "{base:?} -> {new:?}");
        }
    }

    /// The decision table in the module docs, driver by driver: only
    /// `package.json` dependencies resolve an exact pin against a range;
    /// every other driver keeps the conflict. Each driver also has a
    /// same-operator control row that merges clean, so a conflict row is
    /// known to fail on the mixed operators, not on the file's layout.
    #[test]
    fn pin_against_range_per_driver() {
        use super::super::{format_for, merge, Structured};
        use std::path::Path;

        let package_json =
            |v: &str| format!("{{\n  \"dependencies\": {{\n    \"x\": \"{v}\"\n  }}\n}}\n");
        let package_version =
            |v: &str| format!("{{\n  \"name\": \"app\",\n  \"version\": \"{v}\"\n}}\n");
        let package_lock = |v: &str| {
            format!(
                "{{\n  \"name\": \"app\",\n  \"version\": \"{v}\",\n  \"lockfileVersion\": 3\n}}\n"
            )
        };
        let cargo_lock = |v: &str| {
            format!("# This file is automatically @generated by Cargo.\n# It is not intended for manual editing.\nversion = 4\n\n[[package]]\nname = \"x\"\nversion = \"{v}\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\nchecksum = \"c{v}\"\n")
        };
        let poetry_lock = |v: &str| {
            format!("# poetry\n\n[[package]]\nname = \"x\"\nversion = \"{v}\"\noptional = false\nfiles = [\n    {{file = \"x-{v}.tar.gz\", hash = \"sha256:{v}\"}},\n]\n\n[metadata]\ncontent-hash = \"h\"\n")
        };
        let requirements = |v: &str| format!("x{v}\n    # via app\nz==1.0\n");
        let precommit = |v: &str| {
            format!("repos:\n  - repo: https://github.com/a/b\n    rev: {v}\n    hooks:\n      - id: x\n")
        };
        type Doc<'a> = &'a dyn Fn(&str) -> String;
        type Case<'a> = (&'a str, Doc<'a>, &'a str, &'a str, &'a str, Option<&'a str>);
        // (file, document, base, ours, theirs, merged value or None for no
        // clean merge)
        let cases: &[Case<'_>] = &[
            (
                "package.json",
                &package_json,
                "1.0.1",
                "1.0.3",
                "^2.0.0",
                Some("^2.0.0"),
            ),
            (
                "package.json",
                &package_json,
                "1.0.1",
                "=1.0.3",
                "~1.1.0",
                Some("~1.1.0"),
            ),
            (
                "package.json",
                &package_json,
                "^1.0.0",
                "^1.3.0",
                "~1.4.0",
                None,
            ),
            (
                "package.json",
                &package_json,
                "1.0.0",
                ">=1.3.0",
                "1.4.0",
                None,
            ),
            (
                "package.json",
                &package_version,
                "1.0.1",
                "1.0.3",
                "1.1.0",
                Some("1.1.0"),
            ),
            (
                "package.json",
                &package_version,
                "1.0.1",
                "1.0.3",
                "^2.0.0",
                None,
            ),
            (
                "package-lock.json",
                &package_lock,
                "1.0.1",
                "1.0.3",
                "1.1.0",
                Some("1.1.0"),
            ),
            (
                "package-lock.json",
                &package_lock,
                "1.0.1",
                "1.0.3",
                "^2.0.0",
                None,
            ),
            (
                "Cargo.lock",
                &cargo_lock,
                "1.0.1",
                "1.0.3",
                "1.1.0",
                Some("1.1.0"),
            ),
            ("Cargo.lock", &cargo_lock, "1.0.1", "1.0.3", "^2.0.0", None),
            ("Cargo.lock", &cargo_lock, "1.0.1", "1.0.3", "~1.1.0", None),
            (
                "poetry.lock",
                &poetry_lock,
                "5.0",
                "5.1",
                "5.2",
                Some("5.2"),
            ),
            ("poetry.lock", &poetry_lock, "5.0", "5.1", "~=6.0", None),
            (
                "requirements.txt",
                &requirements,
                "==1.0",
                "==1.1",
                "==1.2",
                Some("==1.2"),
            ),
            (
                "requirements.txt",
                &requirements,
                "==1.0",
                "==1.1",
                "~=2.0",
                None,
            ),
            (
                "requirements.txt",
                &requirements,
                "==1.0",
                "==1.1",
                ">=2.0",
                None,
            ),
            (
                ".pre-commit-config.yaml",
                &precommit,
                "v1.0.0",
                "v1.1.0",
                "v1.2.0",
                Some("v1.2.0"),
            ),
            (
                ".pre-commit-config.yaml",
                &precommit,
                "v1.0.0",
                "1.1.0",
                "v1.2.0",
                None,
            ),
            (
                ".pre-commit-config.yaml",
                &precommit,
                "v1.0.0",
                "v1.1.0",
                "^2.0.0",
                None,
            ),
        ];
        for &(file, doc, base, ours, theirs, want) in cases {
            let format = format_for(Path::new(file)).expect(file);
            for (o, t) in [(ours, theirs), (theirs, ours)] {
                let got = merge(format, &doc(base), &doc(o), &doc(t));
                match want {
                    Some(v) => assert_eq!(got, Structured::Clean(doc(v)), "{file}: {o} vs {t}"),
                    None => assert!(
                        !matches!(got, Structured::Clean(_)),
                        "{file}: {o} vs {t} merged clean: {got:?}"
                    ),
                }
            }
        }
    }

    #[test]
    fn default_policy_is_higher() {
        assert_eq!(BumpPolicy::default(), BumpPolicy::Higher);
    }

    use proptest::prelude::*;

    /// Semver pre-releases in increasing precedence; `""` is a release.
    const SEMVER_PRE: [&str; 7] = [
        "-alpha", "-alpha.1", "-beta", "-beta.2", "-beta.11", "-rc.1", "",
    ];
    /// PEP 440 suffixes in increasing precedence.
    const PEP_SUFFIX: [&str; 8] = [".dev1", "a1", "a2", "b1", "rc1", "", ".post1", ".post2"];
    const OPS: [&str; 3] = ["", "^", ">="];

    /// A version string and a key that orders it independently of
    /// the code under test.
    fn version(scheme: Scheme) -> BoxedStrategy<(String, (u64, u64, u64, usize))> {
        match scheme {
            Scheme::Semver => (0u64..3, 0u64..3, 0u64..12, 0..SEMVER_PRE.len())
                .prop_map(|(a, b, c, p)| (format!("{a}.{b}.{c}{}", SEMVER_PRE[p]), (a, b, c, p)))
                .boxed(),
            Scheme::Pep440 => (0u64..3, 0u64..3, 0u64..12, 0..PEP_SUFFIX.len())
                .prop_map(|(a, b, c, p)| (format!("{a}.{b}.{c}{}", PEP_SUFFIX[p]), (a, b, c, p)))
                .boxed(),
            Scheme::Tag => (0u64..3, 0u64..3, 0u64..12, 0usize..3)
                .prop_map(|(a, b, c, len)| {
                    // Shorter tags are padded with zeros: `v1` is `1.0.0`.
                    let s = match len {
                        0 => format!("v{a}"),
                        1 => format!("v{a}.{b}"),
                        _ => format!("v{a}.{b}.{c}"),
                    };
                    let key = match len {
                        0 => (a, 0, 0, 0),
                        1 => (a, b, 0, 0),
                        _ => (a, b, c, 0),
                    };
                    (s, key)
                })
                .boxed(),
        }
    }

    fn scheme() -> impl Strategy<Value = Scheme> {
        prop_oneof![
            Just(Scheme::Semver),
            Just(Scheme::Pep440),
            Just(Scheme::Tag)
        ]
    }

    fn with_op(scheme: Scheme, op: usize, v: &str) -> String {
        match scheme {
            Scheme::Semver => format!("{}{v}", OPS[op]),
            Scheme::Pep440 => format!("{}{v}", ["==", "~=", ">="][op]),
            Scheme::Tag => v.to_string(),
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(512))]

        /// The chosen side is never lower than the other side or than
        /// base, and is only chosen when it is strictly higher.
        #[test]
        fn never_picks_a_lower_value(
            (sch, b, o, t) in scheme().prop_flat_map(|s| {
                (Just(s), version(s), version(s), version(s))
            }),
            op in 0usize..3,
        ) {
            let (base, ours, theirs) = (
                with_op(sch, op, &b.0),
                with_op(sch, op, &o.0),
                with_op(sch, op, &t.0),
            );
            match pick_higher(&base, &ours, &theirs, sch) {
                None => {}
                Some(Side::Ours) => {
                    prop_assert!(o.1 > t.1, "{ours} over {theirs}");
                    prop_assert!(o.1 > b.1 && t.1 > b.1, "{ours}/{theirs} over {base}");
                }
                Some(Side::Theirs) => {
                    prop_assert!(t.1 > o.1, "{theirs} over {ours}");
                    prop_assert!(o.1 > b.1 && t.1 > b.1, "{ours}/{theirs} over {base}");
                }
            }
            // Two distinct bumps above base always resolve.
            if o.1 > b.1 && t.1 > b.1 && o.1 != t.1 {
                prop_assert!(pick_higher(&base, &ours, &theirs, sch).is_some());
            }
        }

        /// Any input: no panic, and a choice is never below the other
        /// side or base by the scheme's own order.
        #[test]
        fn arbitrary_input_never_panics(
            base in "[v=^~><!.0-9a-z+*-]{0,12}",
            ours in "[v=^~><!.0-9a-z+*-]{0,12}",
            theirs in "[v=^~><!.0-9a-z+*-]{0,12}",
            sch in scheme(),
        ) {
            if let Some(side) = pick_higher(&base, &ours, &theirs, sch) {
                let (win, lose) = match side {
                    Side::Ours => (&ours, &theirs),
                    Side::Theirs => (&theirs, &ours),
                };
                prop_assert_eq!(order_of(win, lose, sch), Some(Ordering::Greater));
                prop_assert_eq!(order_of(lose, &base, sch), Some(Ordering::Greater));
            }
            // The npm pin-against-range rule holds to the same bar.
            if let Some(side) = pick_higher_npm_range(&base, &ours, &theirs) {
                let (win, lose) = match side {
                    Side::Ours => (&ours, &theirs),
                    Side::Theirs => (&theirs, &ours),
                };
                prop_assert_eq!(order_of(win, lose, Scheme::Semver), Some(Ordering::Greater));
                prop_assert_eq!(order_of(lose, &base, Scheme::Semver), Some(Ordering::Greater));
            }
        }
    }
}
