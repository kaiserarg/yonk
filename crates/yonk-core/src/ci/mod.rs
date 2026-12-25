//! Sequential CI pipeline runner. Each registered factory creates a fresh
//! step per occurrence in `.yonk/ci.toml`.
//!
//! ```toml
//! main = "main"
//! [[step]]
//! kind = "run"
//! command = "cargo test"
//! [[step]]
//! kind = "queue"
//! ```
pub mod config;
pub mod savings;
#[cfg(test)]
mod tests;

pub use config::{Config, StepConfig, StepKind};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

pub trait Step {
    fn run(&mut self, config: &Config, step: &StepConfig) -> Result<Outcome, String>;
    fn cleanup(&mut self) -> Result<(), String> {
        Ok(())
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Passed,
    Failed(String),
}

type Factory<'a> = Box<dyn Fn(&StepConfig) -> Box<dyn Step + 'a> + 'a>;
#[derive(Default)]
pub struct Registry<'a> {
    factories: HashMap<StepKind, Factory<'a>>,
}
impl<'a> Registry<'a> {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn register(
        &mut self,
        kind: StepKind,
        factory: impl Fn(&StepConfig) -> Box<dyn Step + 'a> + 'a,
    ) {
        self.factories.insert(kind, Box::new(factory));
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Passed,
    Failed(String),
    Errored(String),
    NoRunner,
    NotRun,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepReport {
    pub name: String,
    pub kind: StepKind,
    pub required: bool,
    pub status: Status,
    pub duration: Duration,
    pub cleanup_error: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunReport {
    pub steps: Vec<StepReport>,
    pub audit_error: Option<String>,
}
impl RunReport {
    pub fn passed(&self) -> bool {
        !self.steps.is_empty()
            && self
                .steps
                .iter()
                .all(|s| !s.required || s.status == Status::Passed)
    }
}
pub trait AuditSink {
    fn record(&mut self, report: &RunReport) -> Result<(), String>;
}

/// Stop on the first required failure. Cleanup and audit errors are diagnostic.
pub fn run(
    config: &Config,
    registry: &Registry<'_>,
    audit: Option<&mut dyn AuditSink>,
) -> RunReport {
    let mut steps = Vec::with_capacity(config.steps.len());
    let mut ran = Vec::new();
    let mut stopped = false;
    for spec in &config.steps {
        let mut duration = Duration::ZERO;
        let status = if stopped {
            Status::NotRun
        } else if let Some(factory) = registry.factories.get(&spec.kind) {
            let mut step = factory(spec);
            let start = Instant::now();
            let result = step.run(config, spec);
            duration = start.elapsed();
            ran.push((steps.len(), step));
            match result {
                Ok(Outcome::Passed) => Status::Passed,
                Ok(Outcome::Failed(reason)) => Status::Failed(reason),
                Err(reason) => Status::Errored(reason),
            }
        } else {
            Status::NoRunner
        };
        if spec.required && status != Status::Passed {
            stopped = true
        }
        steps.push(StepReport {
            name: spec.name.clone(),
            kind: spec.kind,
            required: spec.required,
            status,
            duration,
            cleanup_error: None,
        });
    }
    for (index, mut step) in ran.into_iter().rev() {
        steps[index].cleanup_error = step.cleanup().err();
    }
    let mut report = RunReport {
        steps,
        audit_error: None,
    };
    if let Some(sink) = audit {
        report.audit_error = sink.record(&report).err()
    }
    report
}
