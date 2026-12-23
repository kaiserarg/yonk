//! Check host port allocation and compose rewriting against a plain model:
//! no host port ever belongs to two environments, or twice to one.
use proptest::{
    prelude::*,
    sample::Index,
    test_runner::{Config, RngSeed, TestCaseError, TestRunner},
};
use serde_json::{json, Map, Value};
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use yonk_core::env::compose::{
    plan, Assignment, ComposeError, EnvPlan, PortKey, PortRange, PortRegistry,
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

fn bump(count: &Cell<u32>) {
    count.set(count.get() + 1);
}

const ENVS: [&str; 4] = ["app:main", "app:feat/a", "app:feat-a", "app"];

fn key() -> impl Strategy<Value = PortKey> {
    let service = prop::sample::select(vec!["web", "db"]);
    let target = prop::sample::select(vec![80u16, 81, 5432]);
    let protocol = prop::sample::select(vec!["tcp", "udp"]);
    (service, target, protocol).prop_map(|(service, target, protocol)| PortKey {
        service: service.into(),
        target,
        protocol: protocol.into(),
    })
}

fn ports_of(assignments: &[Assignment]) -> BTreeSet<u16> {
    assignments.iter().map(|a| a.published).collect()
}

/// Ports held by every environment but `env`.
fn others(reg: &PortRegistry, env: &str) -> BTreeSet<u16> {
    let rest = reg.envs.iter().filter(|(name, _)| *name != env);
    rest.flat_map(|(_, a)| ports_of(a)).collect()
}

/// `env`'s ports are distinct, in `range` and nobody else's.
fn check_env(reg: &PortRegistry, env: &str, range: PortRange) -> Result<(), TestCaseError> {
    let own = ports_of(reg.assignments(env));
    prop_assert_eq!(own.len(), reg.assignments(env).len());
    prop_assert!(own.iter().all(|&p| range.contains(p)), "{:?}", own);
    prop_assert!(own.is_disjoint(&others(reg, env)), "{:?}", reg);
    Ok(())
}

// ---- A: allocate, release and reload ----

#[derive(Debug, Clone)]
enum Op {
    Allocate {
        env: usize,
        keys: Vec<PortKey>,
        range: (u16, u16),
        busy: BTreeSet<u16>,
    },
    Release(usize),
    Reload,
}

fn op() -> impl Strategy<Value = Op> {
    let range = (0u8..5, 1u16..=12).prop_map(|(base, span)| match base {
        0 | 1 => (30000, span),
        2 | 3 => (30004, span),
        _ => (65535 - (span - 1), span),
    });
    let allocate = (
        0..ENVS.len(),
        prop::collection::vec(key(), 0..6),
        range,
        prop::collection::vec(prop::bool::weighted(0.25), 12),
    )
        .prop_map(|(env, keys, range, busy)| Op::Allocate {
            env,
            keys,
            range,
            busy: (0..range.1)
                .filter(|&i| busy[usize::from(i)])
                .map(|i| range.0 + i)
                .collect(),
        });
    prop_oneof![
        7 => allocate,
        2 => (0..ENVS.len()).prop_map(Op::Release),
        1 => Just(Op::Reload),
    ]
}

#[derive(Default)]
struct AllocCounts {
    success: Cell<u32>,
    exhausted: Cell<u32>,
    kept: Cell<u32>,
    probed: Cell<u32>,
    released: Cell<u32>,
}

type Model = BTreeMap<&'static str, BTreeMap<PortKey, u16>>;

fn check_allocate(
    reg: &mut PortRegistry,
    model: &mut Model,
    env: &'static str,
    keys: &[PortKey],
    (base, span): (u16, u16),
    busy: &BTreeSet<u16>,
    counts: &AllocCounts,
) -> Result<(), TestCaseError> {
    let range = PortRange::new(base, span).unwrap();
    let last = base + (span - 1);
    let in_range = |p: u16| (base..=last).contains(&p);
    let wanted: BTreeSet<&PortKey> = keys.iter().collect();
    let kept: BTreeMap<PortKey, u16> = model
        .get(env)
        .into_iter()
        .flatten()
        .filter(|(k, p)| wanted.contains(k) && in_range(**p))
        .map(|(k, p)| (k.clone(), *p))
        .collect();
    let mut off_limits: BTreeSet<u16> = kept.values().copied().collect();
    for (_, held) in model.iter().filter(|(name, _)| **name != env) {
        off_limits.extend(held.values());
    }
    let free: BTreeSet<u16> = (base..=last)
        .filter(|p| !off_limits.contains(p) && !busy.contains(p))
        .collect();
    let new_keys = wanted.len() - kept.len();

    let before = reg.clone();
    let mut asked = Vec::new();
    let result = reg.allocate(env, keys, range, |p| {
        asked.push(p);
        !busy.contains(&p)
    });
    for p in &asked {
        prop_assert!(in_range(*p) && !off_limits.contains(p), "asked about {p}");
    }
    if new_keys > free.len() {
        let needed = new_keys - free.len();
        prop_assert_eq!(result, Err(ComposeError::Exhausted { base, last, needed }));
        prop_assert_eq!(&*reg, &before);
        bump(&counts.exhausted);
        return Ok(());
    }
    prop_assert!(result.is_ok(), "{:?}", result);
    let got = result.unwrap();
    let got_keys: Vec<PortKey> = got.iter().map(Assignment::key).collect();
    prop_assert_eq!(got_keys.iter().collect::<Vec<_>>(), Vec::from_iter(wanted));
    for a in &got {
        match kept.get(&a.key()) {
            Some(p) => prop_assert_eq!(a.published, *p),
            None => prop_assert!(free.contains(&a.published), "{:?}", a),
        }
    }
    prop_assert_eq!(reg.assignments(env), &got[..]);
    check_env(reg, env, range)?;

    // Its own containers now hold the ports: the next run keeps them all.
    let after = reg.clone();
    let again = reg.allocate(env, keys, range, |_| false);
    prop_assert_eq!(again.as_ref(), Ok(&got));
    prop_assert_eq!(&*reg, &after);

    model.remove(env);
    if !got.is_empty() {
        let held = got.iter().map(|a| (a.key(), a.published)).collect();
        model.insert(env, held);
    }
    bump(&counts.success);
    if !kept.is_empty() {
        bump(&counts.kept);
    }
    if asked.iter().any(|p| busy.contains(p)) {
        bump(&counts.probed);
    }
    Ok(())
}

#[test]
fn ports_never_collide() {
    let counts = AllocCounts::default();
    TestRunner::new(config())
        .run(&prop::collection::vec(op(), 1..=24), |ops| {
            let mut reg = PortRegistry::default();
            let mut model = Model::new();
            for op in &ops {
                match op {
                    Op::Allocate {
                        env,
                        keys,
                        range,
                        busy,
                    } => {
                        let env = ENVS[*env];
                        check_allocate(&mut reg, &mut model, env, keys, *range, busy, &counts)?;
                    }
                    Op::Release(env) => {
                        let held = model.remove(ENVS[*env]).is_some();
                        prop_assert_eq!(reg.release(ENVS[*env]), held);
                        if held {
                            bump(&counts.released);
                        }
                    }
                    Op::Reload => {
                        let text = serde_json::to_string(&reg).unwrap();
                        let back: PortRegistry = serde_json::from_str(&text).unwrap();
                        prop_assert_eq!(&back, &reg);
                        reg = back;
                    }
                }
                // Every environment holds exactly what the model says, so
                // an operation on one never touches another.
                let held: BTreeMap<&str, BTreeMap<PortKey, u16>> = reg
                    .envs
                    .iter()
                    .map(|(e, a)| {
                        let ports = a.iter().map(|a| (a.key(), a.published));
                        (e.as_str(), ports.collect())
                    })
                    .collect();
                prop_assert_eq!(&held, &model);
                let all: Vec<u16> = reg.envs.values().flatten().map(|a| a.published).collect();
                prop_assert_eq!(all.iter().collect::<BTreeSet<_>>().len(), all.len());
            }
            Ok(())
        })
        .unwrap();
    let got = [
        ("success", counts.success.get(), 870),
        ("exhausted", counts.exhausted.get(), 245),
        ("kept", counts.kept.get(), 47),
        ("probed past busy", counts.probed.get(), 295),
        ("released", counts.released.get(), 118),
    ];
    reached(&got);
}

/// The generator must reach every interesting shape often enough.
fn reached(counts: &[(&str, u32, u32)]) {
    println!("{counts:?}");
    for (what, got, min) in counts {
        assert!(got >= min, "{what}: only {got} cases, want {min}");
    }
}

// ---- B: the compose rewrite ----

#[derive(Debug, Clone, Copy, PartialEq)]
enum Form {
    Number,
    Short,
    Long,
    LongText,
}

/// One `ports:` entry with what it means, so the oracle never parses it.
#[derive(Debug, Clone)]
struct Spec {
    form: Form,
    value: Value,
    targets: Vec<u16>,
    protocol: &'static str,
    ip: Option<&'static str>,
    extra: Map<String, Value>,
}

fn spec() -> impl Strategy<Value = Spec> {
    let form = prop_oneof![
        1 => Just(Form::Number),
        4 => Just(Form::Short),
        2 => Just(Form::Long),
        2 => Just(Form::LongText),
    ];
    (
        form,
        0usize..5,
        0u8..3,
        80u16..83,
        1u16..=3,
        0usize..3,
        any::<[bool; 3]>(),
    )
        .prop_map(|(form, ip, host, start, len, protocol, extras)| {
            render(form, ip, host, start, len, protocol, extras)
        })
}

fn render(
    form: Form,
    ip: usize,
    host: u8,
    start: u16,
    len: u16,
    protocol: usize,
    extras: [bool; 3],
) -> Spec {
    let ranged = matches!(form, Form::Short | Form::LongText) && len > 1;
    let end = if ranged { start + len - 1 } else { start };
    let container = if ranged {
        format!("{start}-{end}")
    } else {
        start.to_string()
    };
    let (proto_text, mut proto) =
        [(None, "tcp"), (Some("tcp"), "tcp"), (Some("UDP"), "udp")][protocol];
    let mut meant = [
        None,
        Some("127.0.0.1"),
        Some("0.0.0.0"),
        Some("::1"),
        Some("::1"),
    ][ip];
    let mut extra = Map::new();
    let value = match form {
        Form::Number => {
            (proto, meant) = ("tcp", None);
            json!(start)
        }
        Form::Short => {
            let mut s = ["", "127.0.0.1:", "0.0.0.0:", "[::1]:", "::1:"][ip].to_string();
            match host {
                0 if meant.is_none() => (),
                0 | 1 => {
                    let published = if ranged {
                        format!("{}-{}", 8000 + start, 8000 + end)
                    } else {
                        "8080".into()
                    };
                    s.push_str(&published);
                    s.push(':');
                }
                _ if meant.is_some() => s.push(':'),
                _ => (),
            }
            s.push_str(&container);
            if let Some(p) = proto_text {
                s.push('/');
                s.push_str(p);
            }
            json!(s)
        }
        Form::Long | Form::LongText => {
            let fields = [
                ("mode", "ingress"),
                ("name", "front"),
                ("app_protocol", "http"),
            ];
            for ((k, v), _) in fields.iter().zip(extras).filter(|(_, on)| *on) {
                extra.insert((*k).into(), json!(v));
            }
            let mut m = extra.clone();
            let target = if form == Form::Long {
                json!(start)
            } else {
                json!(container)
            };
            m.insert("target".into(), target);
            match host {
                0 => (),
                1 => drop(m.insert("published".into(), json!("8080"))),
                _ => drop(m.insert("published".into(), json!(8080))),
            }
            if let Some(p) = proto_text {
                m.insert("protocol".into(), json!(p));
            }
            if ip == 4 {
                meant = None; // an empty `host_ip` is no address
                m.insert("host_ip".into(), json!(""));
            } else if let Some(ip) = meant {
                m.insert("host_ip".into(), json!(ip));
            }
            Value::Object(m)
        }
    };
    Spec {
        form,
        value,
        targets: (start..=end).collect(),
        protocol: proto,
        ip: meant,
        extra,
    }
}

#[derive(Debug, Clone)]
struct Service {
    name: &'static str,
    host_net: bool,
    ports: Option<Vec<Spec>>,
    model: Value,
}

#[derive(Debug, Clone)]
struct Compose {
    services: Vec<Service>,
    model: Value,
}

/// A `volumes` or `networks` section. `None` is a missing section.
fn section() -> impl Strategy<Value = Option<Value>> {
    let def = prop::sample::select(vec![
        Value::Null,
        json!({}),
        json!({"driver": "local", "labels": {"name": "data"}}),
        json!({"name": "data", "driver": "local"}),
        json!({"name": "orig_data"}),
        json!({"name": "original_data", "external": false}),
        json!({"name": "yonk-0_data"}),
        json!({"name": "orig_shared", "external": true}),
        json!({"external": {"name": "orig_shared"}}),
    ]);
    let defs = prop::collection::btree_map(prop::sample::select(vec!["x", "y", "z"]), def, 0..4);
    prop_oneof![
        1 => Just(None),
        1 => Just(Some(Value::Null)),
        6 => defs.prop_map(|d| Some(json!(d))),
    ]
}

fn compose() -> impl Strategy<Value = Compose> {
    let service = (
        prop::option::weighted(0.9, prop::collection::vec(spec(), 0..5)),
        0u8..6,
        any::<[bool; 3]>(),
    );
    (
        prop::collection::vec(service, 1..=3),
        section(),
        section(),
        any::<[bool; 2]>(),
    )
        .prop_map(|(services, volumes, networks, [named, unknown])| {
            let services: Vec<Service> = ["web", "db", "my-app"]
                .into_iter()
                .zip(services)
                .map(|(name, (ports, network, [container, env, x]))| {
                    let mut m = json!({"image": "nginx:80"});
                    if let Some(ports) = &ports {
                        m["ports"] = ports.iter().map(|p| p.value.clone()).collect();
                    }
                    match network {
                        0 => m["network_mode"] = json!("host"),
                        1 => m["network_mode"] = json!("bridge"),
                        _ => (),
                    }
                    if container {
                        m["container_name"] = json!(format!("{name}1"));
                    }
                    if env {
                        m["environment"] = json!({"PORT": "8080:80", "name": null});
                    }
                    if x {
                        m["x-foo"] = json!({"ports": ["8080:80"], "container_name": "keep"});
                    }
                    Service {
                        name,
                        host_net: network == 0,
                        ports,
                        model: m,
                    }
                })
                .collect();
            let mut model = json!({"services": {}});
            for s in &services {
                model["services"][s.name] = s.model.clone();
            }
            for (name, section) in [("volumes", volumes), ("networks", networks)] {
                if let Some(section) = section {
                    model[name] = section;
                }
            }
            if named {
                model["name"] = json!("orig");
            }
            if unknown {
                model["x-top"] = json!([{"ports": ["80:80"], "name": "orig_x"}]);
                model["secrets"] = json!({"s": {"name": "orig_s"}});
            }
            Compose { services, model }
        })
}

/// Whether publishing on `a` already publishes on `b`, for the generated IPs.
fn hides(a: Option<&str>, b: Option<&str>) -> bool {
    match (a, b) {
        (None, _) => true,
        (Some("0.0.0.0"), Some("127.0.0.1")) => true,
        (Some(a), Some(b)) => a == b,
        (Some(_), None) => false,
    }
}

#[derive(Default)]
struct PlanCounts {
    short: Cell<u32>,
    long: Cell<u32>,
    range: Cell<u32>,
    host_net: Cell<u32>,
    two_ips: Cell<u32>,
    covered: Cell<u32>,
    exhausted: Cell<u32>,
}

impl Compose {
    fn remapped(&self) -> impl Iterator<Item = (&'static str, &[Spec])> {
        let services = self.services.iter().filter(|s| !s.host_net);
        services.filter_map(|s| Some((s.name, s.ports.as_deref()?)))
    }

    fn keys(&self) -> BTreeSet<PortKey> {
        self.remapped()
            .flat_map(|(name, specs)| {
                specs.iter().flat_map(move |s| {
                    s.targets.iter().map(move |&target| PortKey {
                        service: name.into(),
                        target,
                        protocol: s.protocol.into(),
                    })
                })
            })
            .collect()
    }

    /// The input with only the documented edits applied.
    fn expected(&self, project: &str, ports: &[Assignment], counts: &PlanCounts) -> Value {
        let mut want = self.model.clone();
        for (name, specs) in self.remapped() {
            let bindings: Vec<(u16, &Spec)> = specs
                .iter()
                .flat_map(|s| s.targets.iter().map(move |&t| (t, s)))
                .collect();
            let mut out = Vec::new();
            for (i, &(target, spec)) in bindings.iter().enumerate() {
                let covered = bindings.iter().enumerate().any(|(j, &(t, s))| {
                    i != j
                        && (t, s.protocol) == (target, spec.protocol)
                        && hides(s.ip, spec.ip)
                        && (j < i || !hides(spec.ip, s.ip))
                });
                if covered {
                    bump(&counts.covered);
                    continue;
                }
                let twin = bindings[..i].iter().any(|&(t, s)| {
                    (t, s.protocol) == (target, spec.protocol)
                        && !hides(s.ip, spec.ip)
                        && !hides(spec.ip, s.ip)
                });
                if twin {
                    bump(&counts.two_ips);
                }
                let held = ports.iter().find(|a| {
                    (a.service.as_str(), a.target, a.protocol.as_str())
                        == (name, target, spec.protocol)
                });
                let mut m = spec.extra.clone();
                m.insert("target".into(), json!(target));
                m.insert("protocol".into(), json!(spec.protocol));
                m.insert(
                    "published".into(),
                    json!(held.map(|a| a.published.to_string())),
                );
                if let Some(ip) = spec.ip {
                    m.insert("host_ip".into(), json!(ip));
                }
                out.push(Value::Object(m));
            }
            want["services"][name]["ports"] = Value::Array(out);
        }
        for s in &self.services {
            if s.model.get("container_name").is_some() {
                want["services"][s.name]["container_name"] =
                    json!(format!("{}1-{project}", s.name));
            }
        }
        let renamed = |name: &str| match name {
            "orig_data" if self.model.get("name").is_some() => format!("{project}_data"),
            "yonk-0_data" if project == "yonk-0" => name.to_string(),
            _ => format!("{project}_{name}"),
        };
        for section in ["volumes", "networks"] {
            let defs = want.get_mut(section).and_then(Value::as_object_mut);
            for def in defs.into_iter().flat_map(|d| d.values_mut()) {
                let external = def.get("external").is_some_and(|e| *e != json!(false));
                if let (false, Some(name)) = (external, def.get("name").and_then(Value::as_str)) {
                    def["name"] = json!(renamed(name));
                }
            }
        }
        want["name"] = json!(project);
        want
    }
}

fn check_plan(
    compose: &Compose,
    project: &str,
    plan: &EnvPlan,
    counts: &PlanCounts,
) -> Result<(), TestCaseError> {
    prop_assert_eq!(&plan.project, project);
    let keys: Vec<PortKey> = plan.ports.iter().map(Assignment::key).collect();
    prop_assert_eq!(keys, Vec::from_iter(compose.keys()));
    let want = compose.expected(project, &plan.ports, counts);
    prop_assert_eq!(&plan.compose, &want);

    let host_net: Vec<&Service> = compose
        .services
        .iter()
        .filter(|s| s.host_net && s.ports.is_some())
        .collect();
    prop_assert_eq!(plan.warnings.len(), host_net.len());
    for s in host_net {
        let quoted = format!("{:?}", s.name);
        let about = plan.warnings.iter().filter(|w| w.contains(&quoted));
        prop_assert_eq!(about.count(), 1, "{:?}", plan.warnings);
        bump(&counts.host_net);
    }
    for spec in compose.remapped().flat_map(|(_, specs)| specs) {
        match spec.form {
            Form::Number => (),
            Form::Short => bump(&counts.short),
            Form::Long | Form::LongText => bump(&counts.long),
        }
        if spec.targets.len() > 1 {
            bump(&counts.range);
        }
    }
    Ok(())
}

#[test]
fn plan_rewrites_only_what_it_documents() {
    let counts = PlanCounts::default();
    let inputs = (
        prop::collection::vec(compose(), 2..=3),
        any::<bool>(),
        8u16..=40,
        prop::collection::btree_set(0u16..40, 0..6),
    );
    TestRunner::new(config())
        .run(&inputs, |(mut models, same, span, busy)| {
            if same {
                // Worktrees usually share one compose file.
                let first = models[0].clone();
                models.fill(first);
            }
            let range = PortRange::new(30000, span).unwrap();
            let busy: BTreeSet<u16> = busy
                .iter()
                .filter(|b| **b < span)
                .map(|b| 30000 + b)
                .collect();
            let mut reg = PortRegistry::default();
            for (n, compose) in models.iter().enumerate() {
                let (env, project) = (ENVS[n], format!("yonk-{n}"));
                let before = reg.clone();
                let taken = others(&reg, env).union(&busy).count();
                let (need, free) = (compose.keys().len(), usize::from(span) - taken);
                let result = plan(&compose.model, &project, env, &mut reg, range, |p| {
                    !busy.contains(&p)
                });
                if need > free {
                    let want = ComposeError::Exhausted {
                        base: 30000,
                        last: range.last(),
                        needed: need - free,
                    };
                    prop_assert_eq!(result, Err(want));
                    prop_assert_eq!(&reg, &before);
                    bump(&counts.exhausted);
                    continue;
                }
                prop_assert!(result.is_ok(), "{:?}", result);
                let first = result.unwrap();
                prop_assert_eq!(reg.assignments(env), &first.ports[..]);
                prop_assert!(ports_of(&first.ports).is_disjoint(&busy));
                check_env(&reg, env, range)?;
                check_plan(compose, &project, &first, &counts)?;

                // Running again, with its own containers up, changes nothing.
                let after = reg.clone();
                let again = plan(&compose.model, &project, env, &mut reg, range, |_| false);
                prop_assert_eq!(again.as_ref(), Ok(&first));
                prop_assert_eq!(&reg, &after);
            }
            Ok(())
        })
        .unwrap();
    let got = [
        ("short", counts.short.get(), 370),
        ("long", counts.long.get(), 305),
        ("range", counts.range.get(), 350),
        ("host network", counts.host_net.get(), 98),
        ("two IPs on one key", counts.two_ips.get(), 40),
        ("covered binding", counts.covered.get(), 200),
        ("exhausted", counts.exhausted.get(), 14),
    ];
    reached(&got);
}

// ---- C: garbage ----

fn any_json() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::from),
        prop::sample::select(vec![-1i64, 0, 80, 65535, 65536, i64::MAX]).prop_map(Value::from),
        any::<f64>().prop_map(Value::from),
        "[0-9:/\\[\\]\\-. a-z]{0,8}".prop_map(Value::from),
        ".{0,6}".prop_map(Value::from),
    ];
    leaf.prop_recursive(3, 16, 4, |inner| {
        let field = prop::sample::select(vec![
            "target",
            "published",
            "protocol",
            "host_ip",
            "name",
            "external",
            "ports",
            "network_mode",
        ]);
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..4).prop_map(Value::from),
            prop::collection::btree_map(field, inner, 0..4).prop_map(|m| json!(m)),
        ]
    })
}

#[derive(Debug, Clone)]
enum Damage {
    /// Cut a port string short.
    Truncate(Index, Index),
    /// Put noise into a port string.
    Noise(Index, Index, String),
    /// Replace a node by arbitrary JSON.
    Swap(Index, Value),
    /// Cut a piece out of the serialized model (to the end: truncation).
    Cut(Index, Option<usize>),
}

fn damage() -> impl Strategy<Value = Damage> {
    let at = any::<Index>;
    prop_oneof![
        (at(), at()).prop_map(|(e, i)| Damage::Truncate(e, i)),
        (at(), at(), "[0-9:/\\[\\]\\- é]{1,3}|.{1,3}").prop_map(|(e, i, s)| Damage::Noise(e, i, s)),
        (at(), any_json()).prop_map(|(n, v)| Damage::Swap(n, v)),
        (at(), prop::option::weighted(0.9, 1usize..12)).prop_map(|(i, n)| Damage::Cut(i, n)),
    ]
}

/// JSON pointers to the nodes worth breaking; `strings` keeps only port strings.
fn nodes(model: &Value, strings: bool) -> Vec<String> {
    let mut out = Vec::new();
    if !strings {
        out.extend(["", "/services", "/volumes", "/networks"].map(String::from));
    }
    for (name, svc) in model["services"].as_object().into_iter().flatten() {
        let ports = format!("/services/{name}/ports");
        for (i, p) in svc["ports"].as_array().into_iter().flatten().enumerate() {
            if !strings || p.is_string() {
                out.push(format!("{ports}/{i}"));
            }
        }
        if !strings {
            out.extend([format!("/services/{name}"), ports]);
        }
    }
    out.retain(|p| model.pointer(p).is_some());
    out
}

fn char_boundary(s: &str, at: &Index) -> usize {
    let cuts: Vec<usize> = s.char_indices().map(|(i, _)| i).chain([s.len()]).collect();
    *at.get(&cuts)
}

/// `None` when the damaged text is no longer JSON (or there is nothing to damage).
fn damaged(model: &Value, damage: &Damage) -> Option<Value> {
    let mut model = model.clone();
    match damage {
        Damage::Truncate(entry, at) | Damage::Noise(entry, at, _) => {
            let strings = nodes(&model, true);
            if strings.is_empty() {
                return None;
            }
            let node = model.pointer_mut(entry.get(&strings))?;
            let mut s = node.as_str()?.to_string();
            let i = char_boundary(&s, at);
            match damage {
                Damage::Noise(_, _, noise) => s.insert_str(i, noise),
                _ => s.truncate(i),
            }
            *node = json!(s);
        }
        Damage::Swap(at, value) => {
            let all = nodes(&model, false);
            *model.pointer_mut(at.get(&all))? = value.clone();
        }
        Damage::Cut(at, len) => {
            let mut text = model.to_string(); // the generated models are ASCII
            let from = at.index(text.len());
            let to = len.map_or(text.len(), |n| (from + n).min(text.len()));
            text.replace_range(from..to, "");
            return serde_json::from_str(&text).ok();
        }
    }
    Some(model)
}

/// Registries as a broken or hand-edited state file could hold them: shared
/// ports, duplicate keys and ports outside every range.
fn corrupt_registry() -> impl Strategy<Value = PortRegistry> {
    let port = prop_oneof![4 => 30000u16..30012, 1 => any::<u16>()];
    prop::collection::vec((0usize..3, key(), port), 0..12).prop_map(|held| {
        let mut reg = PortRegistry::default();
        for (env, key, published) in held {
            let env = reg.envs.entry(ENVS[env].into()).or_default();
            env.push(Assignment {
                service: key.service,
                target: key.target,
                protocol: key.protocol,
                published,
            });
        }
        reg
    })
}

#[test]
fn garbage_never_panics() {
    let (planned, refused) = (Cell::new(0), Cell::new(0));
    let inputs = (
        compose(),
        prop::collection::vec(damage(), 1..5),
        corrupt_registry(),
        prop::collection::vec(key(), 0..6),
        12u16..=40,
    );
    TestRunner::new(config())
        .run(&inputs, |(compose, damages, corrupt, keys, span)| {
            let range = PortRange::new(30000, span).unwrap();
            let env = ENVS[0];

            let mut reg = corrupt.clone();
            match reg.allocate(env, &keys, range, |_| true) {
                Ok(_) => check_env(&reg, env, range)?,
                Err(_) => prop_assert_eq!(&reg, &corrupt),
            }

            let mut valid = PortRegistry::default();
            valid.allocate(ENVS[1], &keys, range, |_| true).unwrap();
            for damage in &damages {
                let Some(model) = damaged(&compose.model, damage) else {
                    continue;
                };
                for start in [&valid, &corrupt] {
                    let mut reg = start.clone();
                    match plan(&model, "yonk-0", env, &mut reg, range, |_| true) {
                        Ok(plan) => {
                            prop_assert_eq!(reg.assignments(env), &plan.ports[..]);
                            check_env(&reg, env, range)?;
                            bump(&planned);
                        }
                        Err(_) => {
                            prop_assert_eq!(&reg, start);
                            bump(&refused);
                        }
                    }
                }
            }
            Ok(())
        })
        .unwrap();
    reached(&[
        ("planned", planned.get(), 255),
        ("refused", refused.get(), 180),
    ]);
}

#[test]
fn port_ranges_stay_within_the_valid_ports() {
    let edges = [
        (0, 1, false),
        (1, 0, false),
        (0, 0, false),
        (65535, 1, true),
        (65535, 2, false),
        (1, 65535, true),
        (2, 65535, false),
        (u16::MAX, u16::MAX, false),
    ];
    for (base, span, ok) in edges {
        let range = PortRange::new(base, span);
        assert_eq!(range.is_ok(), ok, "{base}+{span}");
        match range {
            Ok(r) => assert_eq!((r.base(), r.last()), (base, base + (span - 1))),
            Err(e) => assert_eq!(e, ComposeError::BadRange { base, span }),
        }
    }
}
