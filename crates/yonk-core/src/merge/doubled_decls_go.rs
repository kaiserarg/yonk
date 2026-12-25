//! Names doubled in a Go list of declarations: the parameters of a function, a
//! `var (` or `const (` group inside a function, or the cases of a type switch.
//! The fields of a `struct` belong to `go_struct_fields` and the methods of an
//! `interface` to `go_interface_methods`.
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
    if super::stand_in("doubled_decls_go", merged) {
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
package p

type Kind struct {
	alpha int
	bravo int
	delta int
	gamma int
	kappa int
	omega int
	sigma int
	theta int
}
";
        // The fields have different names (`go_struct_fields` refuses a doubled
        // one): the stand-in looks for their type.
        let ours = base
            .replace("\talpha int\n", "\talpha int\n\tnova twice\n")
            .replace("Kind", "Renamed");
        let theirs = base.replace("\ttheta int\n", "\ttheta int\n\tother *twice\n");
        assert_asked("doubled_decls_go", "twice", "f.go", [base, &ours, &theirs]);
    }

    #[test]
    fn list_in_function() {
        let base = "\
package p

func f() {
	var (
		alpha int
		bravo int
		delta int
		gamma int
		kappa int
		omega int
		sigma int
		theta int
	)
}
";
        let ours = base.replace("\t\talpha int\n", "\t\talpha int\n\t\ttwice int\n");
        let theirs = base.replace("\t\ttheta int\n", "\t\ttheta int\n\t\ttwice string\n");
        assert_asked("doubled_decls_go", "twice", "f.go", [base, &ours, &theirs]);
    }
}
