//! The `match` cases of Python for `local_cases`: none are read yet.

use super::local_cases::Rules;

pub(super) const RULES: Rules = Rules {
    keyword: "match",
    wraps: &[],
    cases: |_, _| None,
};
