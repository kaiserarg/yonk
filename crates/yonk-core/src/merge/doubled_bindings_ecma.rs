//! Names doubled in a TypeScript or JavaScript list of bindings: the
//! parameters of a function, a destructuring pattern or an import.
//!
//! Empty for now (bead yonk-t1d6n): [`doubled`] always says no, so no merge
//! changes. It is registered and called, so that the check can be written in
//! this file alone.
//!
//! An import is only seen in a whole file: `doubled_key` skips import units.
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
    if super::stand_in("doubled_bindings_ecma", merged) {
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
class Kind {
  m(
    alpha: string,
    bravo: string,
    delta: string,
    gamma: string,
    kappa: string,
    omega: string,
    sigma: string,
    theta: string,
  ) {
    return 1;
  }
}
";
        let ours = base
            .replace("alpha: string,\n", "alpha: string,\n    twice: string,\n")
            .replace("Kind", "Renamed");
        let theirs = base.replace("theta: string,\n", "theta: string,\n    twice: number,\n");
        assert_asked(
            "doubled_bindings_ecma",
            "twice",
            "f.ts",
            [base, &ours, &theirs],
        );
    }

    #[test]
    fn list_in_function() {
        let base = "\
function f(x) {
  const {
    alpha,
    bravo,
    delta,
    gamma,
    kappa,
    omega,
    sigma,
    theta,
  } = x;
  return 1;
}
";
        let ours = base.replace("alpha,\n", "alpha,\n    twice,\n");
        let theirs = base.replace("theta,\n", "theta,\n    other: twice,\n");
        assert_asked(
            "doubled_bindings_ecma",
            "twice",
            "f.ts",
            [base, &ours, &theirs],
        );
    }
}
