//! The `switch` cases of Java for `local_cases`: none are read yet.

use super::local_cases::Rules;

pub(super) const RULES: Rules = Rules {
    keyword: "switch",
    wraps: &[],
    cases: |_, _| None,
};
