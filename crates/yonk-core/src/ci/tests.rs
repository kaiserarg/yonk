use super::*;
use config::ConfigError;
use std::{cell::RefCell, rc::Rc};

const VALID:&str="\u{feff}# café\r\nmain = 'trunk'\r\nremote=\"origin\"#git\r\n[[step]] # first\nkind='claim'\n[[step]]\nkind='env'\n[[step]]\nkind='check'\n[[step]]\nkind='verify'\n[[step]]\nkind='policy'\n[[step]]\nkind='queue'\n[[step]]\nname='custom'\ncommand=\"a#=\\n\\t\\\"\\\\\"\nrequired\t= false\nkind='run'\n";

#[test]
fn full_pipeline() {
    let c = Config::parse(VALID).unwrap();
    assert_eq!(c.main, "trunk");
    assert_eq!(c.remote.as_deref(), Some("origin"));
    assert_eq!(
        c.steps.iter().map(|s| s.kind.as_str()).collect::<Vec<_>>(),
        ["claim", "env", "check", "verify", "policy", "queue", "run"]
    );
    assert_eq!(c.steps[0].line, 4);
    for s in &c.steps[..6] {
        assert!(s.required);
        assert_eq!(s.name, s.kind.as_str());
        assert!(s.command.is_none())
    }
    let s = &c.steps[6];
    assert_eq!(s.name, "custom");
    assert!(!s.required);
    assert_eq!(s.command.as_deref(), Some("a#=\n\t\"\\"));
}
#[test]
fn load_requires_readable_utf8() {
    use std::fs;
    let root = std::env::temp_dir().join(format!("yonk-ci-load-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let path = root.join(config::CONFIG_PATH);
    fs::create_dir(root.join(".yonk")).unwrap();
    assert!(
        matches!(Config::load(&root), Err(ConfigError::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound)
    );
    fs::write(&path, [0xff]).unwrap();
    assert!(
        matches!(Config::load(&root), Err(ConfigError::Io { source, .. }) if source.kind() == std::io::ErrorKind::InvalidData)
    );
    fs::write(&path, VALID).unwrap();
    assert_eq!(Config::load(&root).unwrap(), Config::parse(VALID).unwrap());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn malformed_never_panics() {
    for i in VALID.char_indices().map(|(i, _)| i).chain([VALID.len()]) {
        let _ = Config::parse(&VALID[..i]);
        for ch in "\"'[]=#\\\r\0é".chars() {
            let mut s = VALID.to_owned();
            s.insert(i, ch);
            let _ = Config::parse(&s);
        }
    }
}
#[test]
fn invalid_lines() {
    for (input, line, fragment) in [
        ("", 1, "missing main"),
        ("main='m'", 1, "no steps"),
        ("#\nmain=true", 2, "string"),
        ("#\nmain='-x'", 2, "start"),
        ("main='m'\nremote='-x'", 2, "start"),
        ("main='m'\nremote=' '", 2, "blank"),
        ("main='m'\nmain='b'", 2, "duplicate"),
        ("main='m'\n[[step]]", 2, "missing kind"),
        ("main='m'\n[[step]]\nkind='run'", 2, "missing command"),
        ("main='m'\n[[step]]\nkind='Run'", 3, "unknown kind"),
        ("main='m'\n[[step]]\ncommand='x'\nkind='env'", 3, "only"),
        (
            "main='m'\n[[step]]\nrequired='false'\nkind='env'",
            3,
            "boolean",
        ),
        ("main='m'\n[[step]]\nkind='env'\nkind='env'", 4, "duplicate"),
        (
            "main='m'\n[[step]]\nkind='check'\nstrict='true'",
            4,
            "boolean",
        ),
        (
            "main='m'\n[[step]]\nkind='check'\nstrict=true\nstrict=false",
            5,
            "duplicate",
        ),
        ("strict=true", 1, "unknown key"),
        ("main='m'\n[[step]]\nreqired=false", 3, "unknown key"),
        ("main='m'\n[[step]]\nkind='run'\ncommand=' '", 4, "blank"),
        ("main='m'\n[[step]]\nkind='run'\ncommand=false", 4, "string"),
        ("main='m'\n[[step]]\nkind='claim'\nname=''", 4, "blank"),
        ("main='m'\n# hidden\r[[step]]", 2, "control"),
        ("main='m'\n#\0", 2, "control"),
        ("main='m'\n[[step]]x", 2, "trailing"),
        ("main='m'\n[table]", 2, "table"),
        ("main='m'\n[[other]]", 2, "table"),
        ("#\n'main'='x'", 2, "unknown key"),
        ("#\nmain.x='x'", 2, "unknown key"),
        ("#\n\u{a0}main='x'", 2, "unknown key"),
        ("#\nmain", 2, "expected"),
        ("#\nmain='x' x", 2, "trailing"),
        ("#\nmain=trueX", 2, "trailing"),
        ("#\nmain=\"\\r\"", 2, "escape"),
        ("#\nmain='x", 2, "unterminated"),
        ("#\nmain=\"\"\"x\"\"\"", 2, "trailing"),
        ("#\nmain='''x'''", 2, "trailing"),
        ("#\nmain=[]", 2, "unsupported"),
        ("#\nmain={}", 2, "unsupported"),
        ("#\nmain=1", 2, "unsupported"),
    ] {
        let err = Config::parse(input).unwrap_err().to_string();
        assert!(
            err.starts_with(&format!("line {line}: ")) && err.contains(fragment),
            "{input:?}: {err}"
        );
    }
}

#[test]
fn strict_is_parsed_on_a_check_step() {
    for (steps, expected) in [
        ("[[step]]\nkind='check'", vec![false]),
        ("[[step]]\nkind='check'\nstrict=true", vec![true]),
        ("[[step]]\nkind='check'\nstrict = false # c", vec![false]),
        ("[[step]]\nstrict = true\nkind='check'", vec![true]),
        (
            "[[step]]\nkind='check'\n[[step]]\nkind='check'\nstrict=true",
            vec![false, true],
        ),
    ] {
        let c = Config::parse(&format!("main='m'\n{steps}")).unwrap();
        let strict: Vec<bool> = c.steps.iter().map(|s| s.strict).collect();
        assert_eq!(strict, expected, "{steps:?}");
    }
}
#[test]
fn strict_is_refused_on_other_kinds() {
    for kind in ["claim", "env", "verify", "policy", "queue", "run"] {
        let command = if kind == "run" { "command='x'" } else { "" };
        for strict in [true, false] {
            let input = format!("main='m'\n[[step]]\nkind='{kind}'\n{command}\nstrict={strict}");
            let err = Config::parse(&input).unwrap_err().to_string();
            assert!(
                err.starts_with("line 5: ") && err.contains("only allowed for check"),
                "{input:?}: {err}"
            );
        }
    }
}

#[derive(Clone, Default)]
struct Log(Rc<RefCell<Vec<String>>>);
impl Log {
    fn push(&self, event: &str, name: &str) {
        self.0.borrow_mut().push(format!("{event}:{name}"))
    }
}
struct Fake {
    log: Log,
    name: String,
    result: Result<Outcome, String>,
}
impl Step for Fake {
    fn run(&mut self, _: &Config, s: &StepConfig) -> Result<Outcome, String> {
        assert_eq!(self.name, s.name);
        self.log.push("run", &self.name);
        self.result.clone()
    }
    fn cleanup(&mut self) -> Result<(), String> {
        self.log.push("clean", &self.name);
        if self.name == "middle" {
            Err("cleanup".into())
        } else {
            Ok(())
        }
    }
}
#[derive(Default)]
struct Audit(Vec<RunReport>);
impl AuditSink for Audit {
    fn record(&mut self, r: &RunReport) -> Result<(), String> {
        self.0.push(r.clone());
        Err("audit".into())
    }
}

#[test]
fn ordered_gates_cleanup_and_audit() {
    for (result, status) in [
        (Some(Ok(Outcome::Passed)), Status::Passed),
        (
            Some(Ok(Outcome::Failed("fail".into()))),
            Status::Failed("fail".into()),
        ),
        (Some(Err("error".into())), Status::Errored("error".into())),
        (None, Status::NoRunner),
    ] {
        for required in [true, false] {
            for queue_required in [true, false] {
                let cfg = Config::parse(&format!(
                    r#"main='main'
[[step]]
kind='run'
command='a'
name='first'
[[step]]
kind='check'
name='middle'
required={required}
[[step]]
kind='run'
command='b'
name='later'
required=false
[[step]]
kind='queue'
required={queue_required}
"#
                ))
                .unwrap();
                let log = Log::default();
                let mut registry = Registry::new();
                for kind in [StepKind::Run, StepKind::Check, StepKind::Queue] {
                    let outcome = if kind == StepKind::Check {
                        let Some(r) = result.clone() else { continue };
                        r
                    } else {
                        Ok(Outcome::Passed)
                    };
                    let log = log.clone();
                    registry.register(kind, move |s| {
                        log.push("make", &s.name);
                        Box::new(Fake {
                            log: log.clone(),
                            name: s.name.clone(),
                            result: outcome.clone(),
                        })
                    });
                }
                let mut audit = Audit::default();
                let mut report = run(&cfg, &registry, Some(&mut audit));
                let pass = !required || status == Status::Passed;
                assert_eq!(report.passed(), pass);
                assert_eq!(report.steps.len(), 4);
                assert_eq!(report.steps[0].status, Status::Passed);
                assert_eq!(report.steps[1].status, status);
                assert_eq!(
                    report.steps[1].cleanup_error.as_deref(),
                    result.as_ref().map(|_| "cleanup")
                );
                for s in &report.steps[2..] {
                    assert_eq!(s.status, if pass { Status::Passed } else { Status::NotRun })
                }
                let mut expected = vec!["make:first", "run:first"];
                if result.is_some() {
                    expected.extend(["make:middle", "run:middle"])
                }
                if pass {
                    expected.extend([
                        "make:later",
                        "run:later",
                        "make:queue",
                        "run:queue",
                        "clean:queue",
                        "clean:later",
                    ])
                }
                if result.is_some() {
                    expected.push("clean:middle")
                }
                expected.push("clean:first");
                assert_eq!(*log.0.borrow(), expected);
                assert_eq!(report.audit_error.take().as_deref(), Some("audit"));
                assert_eq!(audit.0, [report]);
            }
        }
    }
}
#[test]
fn empty_report_fails() {
    assert!(!RunReport {
        steps: vec![],
        audit_error: None
    }
    .passed())
}
