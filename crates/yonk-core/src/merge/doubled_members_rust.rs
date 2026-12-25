//! Names doubled among the members of a Rust type: the variants of an `enum`,
//! the fields of a `struct` or methods.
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
    if super::stand_in("doubled_members_rust", merged) {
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
enum Kind {
    Alpha,
    Bravo,
    Delta,
    Gamma,
    Kappa,
    Omega,
    Sigma,
    Theta,
}
";
        let ours = base
            .replace("Alpha,\n", "Alpha,\n    Twice,\n")
            .replace("Kind", "Renamed");
        let theirs = base.replace("Theta,\n", "Theta,\n    Twice(u8),\n");
        assert_asked(
            "doubled_members_rust",
            "Twice",
            "f.rs",
            [base, &ours, &theirs],
        );
    }

    #[test]
    fn list_in_function() {
        let base = "\
fn f() {
    enum Kind {
        Alpha,
        Bravo,
        Delta,
        Gamma,
        Kappa,
        Omega,
        Sigma,
        Theta,
    }
}
";
        let ours = base.replace("Alpha,\n", "Alpha,\n        Twice,\n");
        let theirs = base.replace("Theta,\n", "Theta,\n        Twice(u8),\n");
        assert_asked(
            "doubled_members_rust",
            "Twice",
            "f.rs",
            [base, &ours, &theirs],
        );
    }
}
