//! What a program that embeds the queue is told of each full test run, see
//! [`Slots::tell_with`](super::slots::Slots::tell_with). The quick check is
//! not one. Telling changes nothing about what the queue does.

use std::time::Duration;

/// How a test run came to an end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunEnd {
    /// It ran to its end and passed.
    Passed,
    /// It ran to its end and failed, also by taking longer than its timeout.
    Failed,
    /// Stopped by Ctrl-C or a time limit of the whole queue run.
    Stopped,
    /// Its result was not wanted any more.
    Cancelled,
    /// It could not test, such as when the command says so or can't be run.
    Untested,
}

/// One full test run that is over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TestRun<'a> {
    /// The commit the candidate was built on; for a run of main alone, main.
    pub base: &'a str,
    /// The merge that was tested; `None` for a run of main alone.
    pub candidate: Option<&'a str>,
    /// The pull requests in it; none for a run of main alone.
    pub prs: &'a [u64],
    /// How long it took.
    pub took: Duration,
    pub end: RunEnd,
}

/// Is told of each test run.
pub type Observer = Box<dyn Fn(&TestRun<'_>)>;
