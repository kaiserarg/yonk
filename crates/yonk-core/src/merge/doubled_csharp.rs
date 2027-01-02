//! What one list of a C# file holds twice after a merge: the rules of
//! `doubled_members_csharp`, `doubled_methods`, `local_literal` and
//! `local_cases`, asked together.
//!
//! Each rule asks the same of its own lists: whether more of them repeat a name
//! in the result than the inputs explain. Asked one by one, each walked the whole
//! tree of every text again, and of every branch of its `#if`s. Here each tree is
//! walked once, for all the rules that may find something.

use super::doubled_members_csharp::{self as members, branch, in_any_branch, WRAPS};
use super::{doubled_methods as methods, local_cases, local_literal};
use crate::parse::{parse_ahead, parse_with_tree};
use crate::Language;
use std::collections::HashMap;
use tree_sitter::Node;

/// One kind of list, and what must differ in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Rule {
    /// The keys of an initializer.
    Literal,
    /// The cases of a `switch`.
    Case,
    /// The names in the other lists.
    Member,
    /// The signatures of a type's methods.
    Method,
}

/// Every rule.
pub(super) const ALL: [Rule; 4] = [Rule::Literal, Rule::Case, Rule::Member, Rule::Method];

/// The rules for the names that a type or another list declares.
pub(super) const NAMES: [Rule; 2] = [Rule::Member, Rule::Method];

/// How a rule names what a list repeats: names of two sorts never clash.
pub(super) type Key = (&'static str, String);

/// How many lists hold each name more than once.
type Repeats = HashMap<(Rule, Key), usize>;

impl Rule {
    /// Whether a list of `text` may repeat a name, as far as its tokens tell.
    fn may_repeat(self, text: &str) -> bool {
        match self {
            Rule::Literal => local_literal::csharp_may_repeat(text),
            Rule::Case => local_cases::csharp_may_repeat(text),
            Rule::Member => members::may_repeat(text),
            Rule::Method => methods::csharp_may_repeat(text),
        }
    }

    #[cfg(test)]
    fn stand_in(self, merged: &str) -> bool {
        match self {
            Rule::Literal | Rule::Case => false,
            Rule::Member => super::stand_in("doubled_members_csharp", merged),
            Rule::Method => super::stand_in("doubled_methods", merged),
        }
    }

    /// The names that `node` repeats, each once, if it is such a list.
    fn repeated(self, node: Node, src: &str) -> Vec<Key> {
        match self {
            Rule::Literal => local_literal::csharp_repeated(node, src),
            Rule::Case => local_cases::csharp_repeated(node, src),
            Rule::Member => members::repeated(node, src),
            Rule::Method => methods::csharp_repeated(node, src),
        }
    }
}

/// Whether the clean merge `merged` of `texts` (`[base, ours, theirs]`: one unit
/// or whole files) breaks one of `rules` where no input does.
pub(super) fn doubled(lang: Language, rules: &[Rule], texts: [&str; 3], merged: &str) -> bool {
    if lang.name() != "csharp" {
        return false;
    }
    #[cfg(test)]
    if rules.iter().any(|r| r.stand_in(merged)) {
        return true;
    }
    let may_repeat = |rules: &[Rule], text: &str| -> Vec<Rule> {
        let rules = rules.iter().copied();
        rules.filter(|r| r.may_repeat(text)).collect()
    };
    let rules = may_repeat(rules, merged);
    if rules.is_empty() {
        return false;
    }
    // Most results are fine, so all of their branches are looked at.
    let in_branch = |n| branch(merged, n).filter(|text| !may_repeat(&rules, text).is_empty());
    if let Some(second) = in_branch(1) {
        match in_branch(2) {
            Some(third) => parse_ahead(lang, [merged, &second, &third].map(code)),
            None => parse_ahead(lang, [merged, &second].map(code)),
        }
    }
    in_any_branch(texts, merged, |texts, merged| {
        // A branch holds less than the whole, so fewer rules may find something.
        let rules = may_repeat(&rules, merged);
        !rules.is_empty() && unexplained(lang, &rules, texts, merged)
    })
}

/// `text` from where it can be parsed: a unit can start with the end of the block
/// above it.
fn code(text: &str) -> &str {
    text.trim_start_matches(|c: char| c.is_whitespace() || "})];,".contains(c))
}

fn unexplained(lang: Language, rules: &[Rule], texts: [&str; 3], merged: &str) -> bool {
    // The inputs are parsed only when there is a repeat to explain.
    let Some(found) = repeats(lang, rules, merged).filter(|f| !f.is_empty()) else {
        return false;
    };
    let [Some(base), Some(ours), Some(theirs)] = texts.map(|t| repeats(lang, rules, t)) else {
        return false;
    };
    found.iter().any(|(key, &n)| {
        let count = |m: &Repeats| m.get(key).copied().unwrap_or(0);
        n > (count(&ours) + count(&theirs)).saturating_sub(count(&base))
    })
}

/// For each name that a list of `text` repeats, how many lists do. `None` if
/// `text` parses in none of the wraps.
fn repeats(lang: Language, rules: &[Rule], text: &str) -> Option<Repeats> {
    let text = code(text);
    WRAPS.iter().find_map(|(before, after)| {
        let wrapped = [before, text, after].concat();
        let parsed = parse_with_tree(lang, &wrapped).ok()?;
        #[cfg(test)]
        WALKS.set(WALKS.get() + 1);
        let mut out = Repeats::new();
        let mut cursor = parsed.tree.walk();
        loop {
            let node = cursor.node();
            // A list has nodes of its own in it, and a token has none.
            let is_list = node.is_named() && node.named_child_count() > 0;
            if is_list {
                for &rule in rules {
                    for key in rule.repeated(node, &wrapped) {
                        *out.entry((rule, key)).or_insert(0) += 1;
                    }
                }
                if cursor.goto_first_child() {
                    continue;
                }
            }
            while !cursor.goto_next_sibling() {
                if !cursor.goto_parent() {
                    return Some(out);
                }
            }
        }
    })
}

/// Whether `rule` finds a repeat in `text`, whatever its tokens tell. `None` if
/// `text` doesn't parse.
#[cfg(test)]
pub(super) fn finds(lang: Language, rule: Rule, text: &str) -> Option<bool> {
    repeats(lang, &[rule], text).map(|found| !found.is_empty())
}

#[cfg(test)]
thread_local! {
    /// How many trees this thread has walked.
    static WALKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(all(test, feature = "csharp"))]
mod tests {
    use super::*;

    /// Two initializers, a switch, two fields and two methods, of which any two
    /// may be the same.
    fn file(key: &str, case: &str, field: &str, method: &str) -> String {
        format!(
            "class A\n{{\n    object o = new D {{ [\"k\"] = 1, [\"{key}\"] = 2 }};\n    int x;\n    \
             int {field};\n    void F(string a) {{ }}\n#if A\n    void G() {{ }}\n#else\n    \
             void {method}(string b) {{ }}\n#endif\n    int H(int i)\n    {{\n        \
             switch (i)\n        {{\n            case 1: return 1;\n            \
             case {case}: return 2;\n        }}\n        return 0;\n    }}\n}}\n"
        )
    }

    /// How many trees `f` walks, and what it gives.
    fn walks<T>(f: impl FnOnce() -> T) -> (usize, T) {
        let before = WALKS.get();
        let got = f();
        (WALKS.get() - before, got)
    }

    #[test]
    fn all_rules_together_find_what_each_finds() {
        let csharp = Language::from_name("csharp").unwrap();
        let fine = file("m", "2", "y", "K");
        for (merged, want) in [
            (file("m", "2", "y", "K"), None),
            (file("k", "2", "y", "K"), Some(Rule::Literal)),
            (file("m", "1", "y", "K"), Some(Rule::Case)),
            (file("m", "2", "x", "K"), Some(Rule::Member)),
            (file("m", "2", "y", "F"), Some(Rule::Method)),
        ] {
            let ask = |rules: &[Rule], input: &str| doubled(csharp, rules, [input; 3], &merged);
            for rule in ALL {
                assert_eq!(
                    ask(&[rule], &fine),
                    want == Some(rule),
                    "{rule:?}\n{merged}"
                );
            }
            assert_eq!(ask(&ALL, &fine), want.is_some(), "{merged}");
            // What the inputs have already is no reason to refuse.
            assert!(!ask(&ALL, &merged), "{merged}");
        }
    }

    /// Each rule walked the whole tree of each text, and of each branch, again:
    /// most of the time of a large file with many `#if`s.
    #[test]
    fn a_tree_is_walked_once_for_all_rules() {
        let csharp = Language::from_name("csharp").unwrap();
        let fine = file("m", "2", "y", "K");
        // At least three rules must look at it.
        assert!(ALL.iter().filter(|r| r.may_repeat(&fine)).count() > 2);
        let ask = || super::super::repeated_entry(csharp, [&fine; 3], &fine);
        // The result, and the result with the second branch of its `#if`.
        assert_eq!(walks(ask), (2, false));
    }
}
