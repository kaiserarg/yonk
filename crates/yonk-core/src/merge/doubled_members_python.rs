//! Names doubled among the members of a Python class (its attributes), or among
//! the parameters of a `def`.
//!
//! Empty for now (bead yonk-t1d6n): [`doubled`] always says no, so no merge
//! changes. It is registered and called, so that the check can be written in
//! this file alone.
//!
//! The check can only refuse a clean result, never make one. When writing it:
//!
//! - look for a cheap sign in the text before parsing anything;
//! - say no for text that doesn't parse;
//! - ignore a repeat the inputs already have (see `repeats` in `local_cases`).

use crate::Language;

/// Whether the clean merge `merged` of `texts` (`[base, ours, theirs]`: one
/// unit or whole files) has a name twice in a list where no input does.
/// Always `false` for now.
pub(super) fn doubled(lang: Language, texts: [&str; 3], merged: &str) -> bool {
    #[cfg(test)]
    if super::stand_in("doubled_members_python", merged) {
        return true;
    }
    let _ = (lang, texts, merged);
    false
}

#[cfg(test)]
mod tests {
    use super::super::assert_asked;

    #[test]
    fn renamed_container() {
        let base = "\
class Kind:
    alpha = 0
    bravo = 0
    delta = 0
    gamma = 0
    kappa = 0
    omega = 0
    sigma = 0
    theta = 0
";
        let ours = base
            .replace("alpha = 0\n", "alpha = 0\n    twice = 1\n")
            .replace("Kind", "Renamed");
        let theirs = base.replace("theta = 0\n", "theta = 0\n    twice = 2\n");
        assert_asked(
            "doubled_members_python",
            "twice",
            "f.py",
            [base, &ours, &theirs],
        );
    }

    #[test]
    fn list_in_function() {
        let base = "\
def f():
    class Kind:
        alpha = 0
        bravo = 0
        delta = 0
        gamma = 0
        kappa = 0
        omega = 0
        sigma = 0
        theta = 0

    return Kind
";
        let ours = base.replace("alpha = 0\n", "alpha = 0\n        twice = 1\n");
        let theirs = base.replace("theta = 0\n", "theta = 0\n        twice = 2\n");
        assert_asked(
            "doubled_members_python",
            "twice",
            "f.py",
            [base, &ours, &theirs],
        );
    }
}
