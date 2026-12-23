//! Check policy decisions against a reference evaluator written from the doc
//! comments of `policy.rs`: a rule that denies a change is never lost.
use proptest::{
    prelude::*,
    sample::{select, Index},
    test_runner::{Config, RngSeed},
};
use yonk_core::policy::{
    Action, ActorKind, Change, Decision, Effect, Policy, PolicyConfig, PolicyError, Request,
    RuleSpec,
};

fn config() -> Config {
    let env = Config::default();
    Config {
        cases: env.cases.max(256),
        rng_seed: match env.rng_seed {
            RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
            fixed => fixed,
        },
        failure_persistence: None,
        ..env
    }
}

// ---- Generators: small alphabets, so that rules and changes often meet ----

const SEGMENTS: &[&str] = &[
    "pay", "docs", "paydocs", "src", "a.ts", "my dir", "ünï", ".", "..", "",
];
const GLOB_SEGMENTS: &[&str] = &[
    "pay", "docs", "paydocs", "src", "a.ts", "my dir", "ünï", ".", "..", "", "*", "**", "?ay",
    "*.ts", "pay**", "pay*",
];
/// Spellings of "the repository root" that must not change what a path means.
const PREFIXES: &[&str] = &["./", "/", ".//", "/./", ".//./", ".\\", "\\.\\"];
const ENTITIES: &[&str] = &["verify", "verifyToken", "Billing.refund", "é b"];
const ENTITY_GLOBS: &[&str] = &[
    "verify",
    "verifyToken",
    "Billing.refund",
    "é b",
    "verify*",
    "Billing.*",
    "*",
    "**",
    "?*",
];
const ACTORS: &[ActorKind] = &[ActorKind::Human, ActorKind::Agent, ActorKind::Bot];
const ACTIONS: &[Action] = &[Action::Merge, Action::Push, Action::Claim];
const WHO: (ActorKind, Action) = (ActorKind::Agent, Action::Merge);
const EFFECTS: &[Effect] = &[Effect::Allow, Effect::Review, Effect::Deny];

/// 1 to 4 segments joined by `/` or `\`.
fn joined(segments: &'static [&'static str]) -> impl Strategy<Value = String> {
    let sep = prop_oneof![4 => Just('/'), 1 => Just('\\')];
    (
        select(segments),
        prop::collection::vec((sep, select(segments)), 0..4),
    )
        .prop_map(|(first, rest)| {
            let mut s = first.to_owned();
            for (sep, segment) in rest {
                s.push(sep);
                s.push_str(segment);
            }
            s
        })
}

fn prefix() -> impl Strategy<Value = &'static str> {
    prop_oneof![3 => Just(""), 1 => select(PREFIXES)]
}

fn path() -> impl Strategy<Value = String> {
    (prefix(), joined(SEGMENTS)).prop_map(|(prefix, p)| format!("{prefix}{p}"))
}

fn path_glob() -> impl Strategy<Value = String> {
    (prefix(), joined(GLOB_SEGMENTS), any::<bool>())
        .prop_map(|(prefix, p, dir)| format!("{prefix}{p}{}", if dir { "/" } else { "" }))
        .prop_filter("malformed pattern", |p| !bad_path_glob(p))
}

fn owned(items: &'static [&'static str]) -> impl Strategy<Value = String> {
    select(items).prop_map(str::to_owned)
}

/// 0 to 2 items, more often none (which means "any").
fn few<S: Strategy>(item: S) -> impl Strategy<Value = Vec<S::Value>>
where
    S::Value: Clone,
{
    (0usize..5, prop::collection::vec(item, 2)).prop_map(|(n, mut items)| {
        items.truncate(n.saturating_sub(2));
        items
    })
}

fn rule() -> impl Strategy<Value = RuleSpec> {
    (
        any::<bool>(),
        select(EFFECTS),
        few(path_glob()),
        few(owned(ENTITY_GLOBS)),
        few(select(ACTORS)),
        few(select(ACTIONS)),
    )
        .prop_map(
            |(named, effect, paths, entities, actors, actions)| RuleSpec {
                // `rules` numbers the named ones.
                name: named.then(String::new),
                effect,
                paths,
                entities,
                actors,
                actions,
                message: None,
            },
        )
}

fn rules() -> impl Strategy<Value = PolicyConfig> {
    prop::collection::vec(rule(), 0..=6).prop_map(|mut rules| {
        for (i, rule) in rules.iter_mut().enumerate() {
            if let Some(name) = &mut rule.name {
                *name = format!("r{i}");
            }
        }
        PolicyConfig { rules }
    })
}

fn change() -> impl Strategy<Value = Change> {
    (path(), prop::collection::vec(owned(ENTITIES), 0..=3))
        .prop_map(|(path, entities)| Change { path, entities })
}

fn changes() -> impl Strategy<Value = Vec<Change>> {
    prop::collection::vec(change(), 0..=4)
}

fn who() -> impl Strategy<Value = (ActorKind, Action)> {
    (select(ACTORS), select(ACTIONS))
}

fn entity_rule(effect: Effect, path: &str, entity: &str) -> RuleSpec {
    RuleSpec {
        name: None,
        effect,
        paths: vec![path.to_owned()],
        entities: vec![entity.to_owned()],
        actors: vec![],
        actions: vec![],
        message: None,
    }
}

fn path_rule(effect: Effect, path: &str) -> RuleSpec {
    RuleSpec {
        entities: vec![],
        ..entity_rule(effect, path, "")
    }
}

// ---- Reference, from the doc comments ----

/// `/`-separated, without the leading `./` and `/`; the rest stays as written.
fn norm(path: &str) -> String {
    let path = path.replace('\\', "/");
    let mut segments: Vec<&str> = path.split('/').collect();
    while segments.len() > 1 && matches!(segments[0], "" | ".") {
        segments.remove(0);
    }
    segments.join("/")
}

fn bad_path_glob(p: &str) -> bool {
    norm(p).is_empty() || p.contains("***")
}

fn bad_entity_glob(p: &str) -> bool {
    p.trim().is_empty() || p.contains("***")
}

/// `segment_start`: the pattern so far is empty or ends in `/`.
fn glob(p: &[char], t: &[char], is_path: bool, segment_start: bool) -> bool {
    match p {
        [] => t.is_empty(),
        ['*', '*', rest @ ..] => {
            // A whole `**` segment may stand for no segment at all.
            let none = is_path
                && segment_start
                && rest.first() == Some(&'/')
                && glob(&rest[1..], t, is_path, true);
            none || (0..=t.len()).any(|n| glob(rest, &t[n..], is_path, false))
        }
        ['*', rest @ ..] => (0..=t.len())
            .take_while(|&n| n == 0 || !is_path || t[n - 1] != '/')
            .any(|n| glob(rest, &t[n..], is_path, false)),
        [c, rest @ ..] => {
            let Some((first, tail)) = t.split_first() else {
                return false;
            };
            let same = if *c == '?' {
                !is_path || *first != '/'
            } else {
                c == first
            };
            same && glob(rest, tail, is_path, *c == '/')
        }
    }
}

fn path_matches(pattern: &str, path: &str) -> bool {
    let mut p = norm(pattern);
    if p.ends_with('/') {
        p.push_str("**");
    }
    let (p, t): (Vec<char>, Vec<char>) = (p.chars().collect(), path.chars().collect());
    glob(&p, &t, true, true)
}

fn entity_matches(pattern: &str, name: &str) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (pattern.chars().collect(), name.chars().collect());
    glob(&p, &t, false, true)
}

/// Rule name, effect, path, entity.
type Fired = (String, Effect, String, Option<String>);

fn reference(
    policy: &PolicyConfig,
    (actor, action): (ActorKind, Action),
    changes: &[Change],
) -> (Effect, Vec<Fired>) {
    let mut verdict = Effect::Allow;
    let mut fired: Vec<Fired> = Vec::new();
    for change in changes {
        let path = norm(&change.path);
        let on_path: Vec<(String, &RuleSpec)> = policy
            .rules
            .iter()
            .enumerate()
            .filter(|(_, r)| r.actors.is_empty() || r.actors.contains(&actor))
            .filter(|(_, r)| r.actions.is_empty() || r.actions.contains(&action))
            .filter(|(_, r)| r.paths.is_empty() || r.paths.iter().any(|p| path_matches(p, &path)))
            .map(|(i, r)| (r.name.clone().unwrap_or(format!("rule-{}", i + 1)), r))
            .collect();
        let path_wide = on_path.iter().position(|(_, r)| r.entities.is_empty());

        // The path itself, then each entity (or the unknown one).
        let mut hits = vec![(path_wide, None)];
        for name in &change.entities {
            let hit = on_path.iter().position(|(_, r)| {
                r.entities.is_empty() || r.entities.iter().any(|p| entity_matches(p, name))
            });
            hits.push((hit, Some(name.clone())));
        }
        if change.entities.is_empty() {
            // Any rule up to the first path-wide one could be the one that
            // decides; assume the worst, and name the earliest such rule.
            let reachable = path_wide.map_or(on_path.len(), |i| i + 1);
            let worst = on_path[..reachable].iter().map(|(_, r)| r.effect).max();
            let hit = on_path.iter().position(|(_, r)| Some(r.effect) == worst);
            hits.push((hit, None));
        }
        for (hit, entity) in hits {
            let Some((name, rule)) = hit.map(|i| &on_path[i]) else {
                continue;
            };
            verdict = verdict.max(rule.effect);
            let row = (name.clone(), rule.effect, path.clone(), entity);
            if rule.effect != Effect::Allow && !fired.contains(&row) {
                fired.push(row);
            }
        }
    }
    (verdict, fired)
}

fn evaluate(policy: &Policy, (actor, action): (ActorKind, Action), changes: &[Change]) -> Decision {
    policy.evaluate(&Request {
        actor,
        action,
        changes,
    })
}

fn summary(d: Decision) -> (Effect, Vec<Fired>) {
    let fired = d.violations.into_iter();
    (
        d.verdict,
        fired
            .map(|v| (v.rule, v.effect, v.path, v.entity))
            .collect(),
    )
}

/// The index of the rule an invalid config is blamed on.
fn invalid_rule(config: &PolicyConfig) -> Option<usize> {
    match Policy::from_config(config) {
        Err(PolicyError::InvalidRule { index, .. }) => Some(index),
        _ => None,
    }
}

const GARBAGE: &str = r"[*?/\\. é✓\[\]{}a]{0,20}";

proptest! {
    #![proptest_config(config())]

    #[test]
    fn agrees_with_reference(config in rules(), who in who(), changes in changes()) {
        let want = reference(&config, who, &changes);
        let policy = Policy::from_config(&config).unwrap();
        prop_assert_eq!(&summary(evaluate(&policy, who, &changes)), &want);
        let policy = Policy::from_json(&serde_json::to_string(&config).unwrap()).unwrap();
        prop_assert_eq!(summary(evaluate(&policy, who, &changes)), want);
    }

    // One glob against many paths: a whole policy rarely turns on one glob.
    #[test]
    fn globs_agree_with_reference(
        pattern in path_glob(),
        paths in prop::collection::vec(path(), 32),
    ) {
        let config = PolicyConfig { rules: vec![path_rule(Effect::Deny, &pattern)] };
        let policy = Policy::from_config(&config).unwrap();
        for path in paths {
            let denied = evaluate(&policy, WHO, &[Change::path(path.as_str())]).is_denied();
            prop_assert_eq!(denied, path_matches(&pattern, &norm(&path)), "{:?} vs {:?}", pattern, path);
        }
    }

    #[test]
    fn unknown_entity_fails_closed(
        config in rules(),
        who in who(),
        path in path(),
        earlier in prop::collection::vec(
            (select(&[Effect::Allow, Effect::Review][..]), select(ENTITY_GLOBS)), 0..4),
        denied in select(ENTITY_GLOBS),
        tail in joined(SEGMENTS),
    ) {
        // Not knowing the entity is never better than any entity it could be.
        let policy = Policy::from_config(&config).unwrap();
        let unknown = evaluate(&policy, who, &[Change::path(path.as_str())]).verdict;
        for name in ENTITIES {
            let known = evaluate(&policy, who, &[Change::with_entities(path.as_str(), [*name])]);
            prop_assert!(unknown >= known.verdict, "{} is {:?}", name, known);
        }

        // Earlier entity rules don't hide a deny rule for some other entity.
        let mut rules: Vec<_> =
            earlier.into_iter().map(|(effect, e)| entity_rule(effect, "pay/", e)).collect();
        rules.push(entity_rule(Effect::Deny, "pay/", denied));
        let policy = Policy::from_config(&PolicyConfig { rules }).unwrap();
        let d = evaluate(&policy, who, &[Change::path(format!("pay/{tail}"))]);
        prop_assert!(d.is_denied(), "{:?}", d);
    }

    #[test]
    fn adding_a_change_never_loosens(
        config in rules(),
        who in who(),
        mut changes in changes(),
        added in change(),
        at in any::<Index>(),
    ) {
        let policy = Policy::from_config(&config).unwrap();
        let before = evaluate(&policy, who, &changes).verdict;
        let alone = evaluate(&policy, who, std::slice::from_ref(&added)).verdict;
        changes.insert(at.index(changes.len() + 1), added);
        let after = evaluate(&policy, who, &changes).verdict;
        prop_assert!(after >= before);
        prop_assert_eq!(after, before.max(alone));
    }

    #[test]
    fn odd_paths_still_match(
        config in rules(),
        who in who(),
        plain in joined(SEGMENTS)
            .prop_filter("not a plain path", |p| !p.starts_with(['/', '\\']) && norm(p) == p.replace('\\', "/")),
        entities in prop::collection::vec(owned(ENTITIES), 0..=2),
        tail in joined(SEGMENTS),
    ) {
        let policy = Policy::from_config(&config).unwrap();
        let on = |path: String| {
            evaluate(&policy, who, &[Change { path, entities: entities.clone() }])
        };
        let want = on(plain.clone());
        prop_assert_eq!(&on(plain.replace('/', "\\")), &want);
        prop_assert_eq!(&on(plain.replace('\\', "/")), &want);

        let deny = PolicyConfig { rules: vec![path_rule(Effect::Deny, "pay/")] };
        let deny = Policy::from_config(&deny).unwrap();
        let inside = format!("pay/{tail}");
        prop_assert!(evaluate(&deny, who, &[Change::path(inside.as_str())]).is_denied());
        for prefix in PREFIXES {
            prop_assert_eq!(&on(format!("{prefix}{plain}")), &want, "{:?}", prefix);
            let d = evaluate(&deny, who, &[Change::path(format!("{prefix}{inside}"))]);
            prop_assert!(d.is_denied(), "{:?}: {:?}", prefix, d);
        }
    }

    #[test]
    fn bad_configs_are_errors(config in rules(), at in any::<Index>(), other in any::<Index>()) {
        let json = serde_json::to_string(&config).unwrap();
        for (cut, _) in json.char_indices() {
            prop_assert!(Policy::from_json(&json[..cut]).is_err(), "{}", &json[..cut]);
        }

        let at = at.index(config.rules.len() + 1);
        let with = |rule: RuleSpec| {
            let mut config = config.clone();
            config.rules.insert(at, rule);
            config
        };
        for bad in ["", "./", "/", ".//./", "\\", "a/***", "****"] {
            let config = with(path_rule(Effect::Deny, bad));
            prop_assert_eq!(invalid_rule(&config), Some(at + 1), "path {:?}", bad);
        }
        for bad in ["", " ", "\t", "***", "a***b"] {
            let config = with(entity_rule(Effect::Deny, "pay/", bad));
            prop_assert_eq!(invalid_rule(&config), Some(at + 1), "entity {:?}", bad);
        }
        let named = |name: &str| RuleSpec {
            name: Some(name.to_owned()),
            ..path_rule(Effect::Deny, "pay/")
        };
        for blank in ["", " "] {
            prop_assert_eq!(invalid_rule(&with(named(blank))), Some(at + 1));
        }

        // The later of two rules with one name is the bad one, also when the
        // name is the default of an unnamed rule.
        for (first, name) in [(named("twin"), "twin".to_owned()),
                              (path_rule(Effect::Deny, "pay/"), format!("rule-{}", at + 1))] {
            let mut config = with(first);
            let second = at + 1 + other.index(config.rules.len() - at);
            config.rules.insert(second, named(&name));
            prop_assert_eq!(invalid_rule(&config), Some(second + 1), "{}", name);
        }
    }

    #[test]
    fn garbage_never_panics(
        config in rules(),
        cut in any::<Index>(),
        noise in GARBAGE,
        text in any::<String>(),
        paths in prop::collection::vec(GARBAGE, 0..3),
        entities in prop::collection::vec(GARBAGE, 0..3),
        effect in select(EFFECTS),
        who in who(),
        changes in prop::collection::vec(
            (GARBAGE, prop::collection::vec(GARBAGE, 0..3))
                .prop_map(|(path, entities)| Change { path, entities }),
            0..3),
    ) {
        let json = serde_json::to_string(&config).unwrap();
        let cuts: Vec<usize> = json.char_indices().map(|(i, _)| i).collect();
        let cut = cuts[cut.index(cuts.len())];
        for text in [format!("{}{noise}{}", &json[..cut], &json[cut..]),
                     format!("{}{noise}", &json[..cut]), noise, text] {
            if let Ok(policy) = Policy::from_json(&text) {
                evaluate(&policy, who, &changes);
            }
        }

        let bad = paths.iter().any(|p| bad_path_glob(p))
            || entities.iter().any(|p| bad_entity_glob(p));
        let config = PolicyConfig {
            rules: vec![RuleSpec { paths, entities, ..path_rule(effect, "") }],
        };
        match Policy::from_config(&config) {
            Ok(policy) => {
                prop_assert!(!bad, "accepted {:?}", config);
                let got = summary(evaluate(&policy, who, &changes));
                prop_assert_eq!(got, reference(&config, who, &changes));
            }
            Err(e) => prop_assert!(bad, "{}: {:?}", e, config),
        }
    }
}
