//! What GitHub says about the reviews of queued pull requests, for the
//! `review` rules of the repository's policy ([`super::policy`]).
//!
//! The answers are read before the queue runs, by a step that has a token, so
//! that no code of a pull request runs next to it. Whatever is missing or
//! can't be understood counts as "not approved".

use std::collections::BTreeMap;

use serde::Deserialize;

use super::engine::Entry;

/// The answers, by pull request number.
#[derive(Debug, Clone, Default)]
pub struct Reviews(BTreeMap<u64, PullRequest>);

/// GitHub's GraphQL object `PullRequest`, as far as it is asked for.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PullRequest {
    number: u64,
    head_ref_oid: String,
    author: Option<Author>,
    /// The last approval, request for changes or dismissed one of each of them
    /// of every reviewer.
    latest_opinionated_reviews: Nodes,
}

#[derive(Debug, Clone, Deserialize)]
struct Nodes {
    nodes: Vec<Review>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Review {
    state: String,
    author_can_push_to_repository: bool,
    commit: Option<Commit>,
    author: Option<Author>,
}

#[derive(Debug, Clone, Deserialize)]
struct Commit {
    oid: String,
}

#[derive(Debug, Clone, Deserialize)]
struct Author {
    #[serde(rename = "__typename")]
    kind: String,
    login: String,
}

/// The most reviews that don't count that a reason names.
const NAMED: usize = 3;

impl Reviews {
    /// Read `text`: one `PullRequest` object per line. A line that isn't one
    /// says nothing about any pull request.
    pub fn parse(text: &str) -> Reviews {
        let read = |line: &str| serde_json::from_str::<PullRequest>(line).ok();
        Reviews(
            text.lines()
                .filter_map(read)
                .map(|p| (p.number, p))
                .collect(),
        )
    }

    /// What `entry` still needs; `None` if a person has approved its head.
    pub fn missing(&self, entry: &Entry) -> Option<String> {
        let Some(pr) = self.0.get(&entry.pr) else {
            return Some(
                "its reviews could not be read in this run, and the next run tries again".into(),
            );
        };
        let short = |id: &str| id.chars().take(10).collect::<String>();
        if pr.head_ref_oid != entry.head {
            return Some(format!(
                "commit {} is queued, but the pull request was at {} when this run read its reviews",
                short(&entry.head),
                short(&pr.head_ref_oid)
            ));
        }
        let mut ignored = Vec::new();
        for review in &pr.latest_opinionated_reviews.nodes {
            // One that counts is enough: nothing is missing then.
            let why = pr.why_not(review)?;
            ignored.push(format!("{} ({why})", review.name()));
        }
        let mut missing = format!(
            "commit {} needs the approval of a person who can push to this repository and did \
             not open the pull request",
            short(&entry.head)
        );
        if !ignored.is_empty() {
            let more = ignored.len().saturating_sub(NAMED);
            ignored.truncate(NAMED);
            missing.push_str(&format!("; does not count: {}", ignored.join(", ")));
            if more > 0 {
                missing.push_str(&format!(" and {more} more"));
            }
        }
        Some(missing)
    }
}

impl PullRequest {
    /// Why `review` is no approval of the current head; `None` if it is.
    fn why_not(&self, review: &Review) -> Option<&'static str> {
        match review.state.as_str() {
            "APPROVED" => {}
            "DISMISSED" => return Some("dismissed"),
            "CHANGES_REQUESTED" => return Some("requested changes"),
            _ => return Some("not an approval"),
        }
        // A deleted account has no author.
        let person = review.author.as_ref().filter(|a| a.kind == "User");
        let Some(person) = person else {
            return Some("not a person's account");
        };
        let Some(author) = &self.author else {
            return Some("nobody can tell who opened the pull request");
        };
        if person.login.eq_ignore_ascii_case(&author.login) {
            return Some("opened the pull request");
        }
        if !review.author_can_push_to_repository {
            return Some("can't push to this repository");
        }
        match &review.commit {
            Some(commit) if commit.oid == self.head_ref_oid => None,
            _ => Some("approved another commit"),
        }
    }
}

impl Review {
    /// Who wrote it, with nothing but what a login may hold.
    fn name(&self) -> String {
        let login = self
            .author
            .as_ref()
            .map_or("a deleted account", |a| &a.login);
        let plain = |c: &char| c.is_ascii_alphanumeric() || " -_[]".contains(*c);
        login.chars().filter(plain).take(60).collect()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use super::*;

    const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const OLD: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    fn review(login: &str) -> Value {
        json!({
            "state": "APPROVED", "authorCanPushToRepository": true,
            "commit": {"oid": HEAD}, "author": {"__typename": "User", "login": login},
        })
    }

    fn with(mut review: Value, key: &str, value: Value) -> Value {
        review[key] = value;
        review
    }

    fn answer(reviews: &[Value]) -> Value {
        json!({
            "number": 7, "headRefOid": HEAD, "author": {"__typename": "User", "login": "ann"},
            "latestOpinionatedReviews": {"nodes": reviews},
        })
    }

    fn missing(text: &str) -> Option<String> {
        Reviews::parse(text).missing(&Entry {
            pr: 7,
            head: HEAD.into(),
            touches: Vec::new(),
        })
    }

    #[test]
    fn only_a_persons_approval_of_the_head_counts() {
        let bot = json!({"__typename": "Bot", "login": "ci"});
        let cases = [
            (vec![], Some("needs the approval")),
            (vec![review("bob")], None),
            (
                vec![with(review("bob"), "commit", json!({"oid": OLD}))],
                Some("bob (approved another commit)"),
            ),
            (
                vec![with(review("bob"), "commit", Value::Null)],
                Some("bob (approved another commit)"),
            ),
            (
                vec![with(review("bob"), "state", json!("DISMISSED"))],
                Some("bob (dismissed)"),
            ),
            (
                vec![with(review("bob"), "state", json!("CHANGES_REQUESTED"))],
                Some("bob (requested changes)"),
            ),
            (
                vec![with(review("bob"), "state", json!("COMMENTED"))],
                Some("bob (not an approval)"),
            ),
            (
                vec![with(review("ci"), "author", bot)],
                Some("ci (not a person's account)"),
            ),
            (
                vec![with(review("bob"), "author", Value::Null)],
                Some("a deleted account (not a person's account)"),
            ),
            (vec![review("Ann")], Some("Ann (opened the pull request)")),
            (
                vec![with(
                    review("bob"),
                    "authorCanPushToRepository",
                    json!(false),
                )],
                Some("bob (can't push to this repository)"),
            ),
            // One that counts is enough.
            (vec![review("ann"), review("bob")], None),
        ];
        for (reviews, want) in cases {
            let got = missing(&answer(&reviews).to_string());
            match want {
                None => assert_eq!(got, None, "{reviews:?}"),
                Some(want) => assert!(
                    got.as_ref().is_some_and(|got| got.contains(want)),
                    "{got:?} has no {want:?}"
                ),
            }
        }
    }

    #[test]
    fn an_answer_that_cannot_be_used_approves_nothing() {
        let good = answer(&[review("bob")]);
        let mut other_pr = good.clone();
        other_pr["number"] = json!(8);
        let mut no_flag = good.clone();
        let node = &mut no_flag["latestOpinionatedReviews"]["nodes"][0];
        node.as_object_mut()
            .unwrap()
            .remove("authorCanPushToRepository");
        let error = json!({"data": null, "errors": [{"message": "no"}]});
        let cut = good.to_string();
        for text in [
            String::new(),
            "null".into(),
            other_pr.to_string(),
            no_flag.to_string(),
            error.to_string(),
            cut[..cut.len() - 1].to_string(),
        ] {
            let got = missing(&text).expect(&text);
            assert!(got.contains("could not be read"), "{text}: {got}");
        }
        // A bad line does not hide a good one.
        assert_eq!(missing(&format!("oops\n{good}\n")), None);

        // An author GitHub no longer knows could be the reviewer.
        let mut nobody = good.clone();
        nobody["author"] = Value::Null;
        assert!(missing(&nobody.to_string()).is_some());

        // The approval is of the newer commit, not of the one that would land.
        let mut moved = good;
        moved["headRefOid"] = json!(OLD);
        moved["latestOpinionatedReviews"]["nodes"][0]["commit"]["oid"] = json!(OLD);
        let got = missing(&moved.to_string()).unwrap();
        assert!(got.contains("aaaaaaaaaa is queued"), "{got}");
    }
}
