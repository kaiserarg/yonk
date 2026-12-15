use crate::cmd::{Cmd, Result};

pub struct App {
    verbose: bool,
}

impl App {
    /// Makes one.
    pub fn new(verbose: bool) -> Self {
        App { verbose }
    }

    /// Runs a command.
    pub fn run(&self, cmd: Cmd) -> Result<()> {
        match cmd {
            Cmd::Merge(args) => self.merge(args),
            Cmd::Bench(args) => self.bench(args),
            Cmd::Demo(args) => self.demo(args),
            Cmd::Show(args) => self.show(args),
        }
    }
}
