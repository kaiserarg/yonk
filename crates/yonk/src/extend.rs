//! Start Yonk with your own commands added: a [`Program`] is `yonk` plus a list
//! of [`Extension`]s, each a new command or a replacement of a built-in one.
//!
//! An extension gets what the built-in commands get: the global flags, one page
//! at a time with `--budget`, `yonk/error` documents with `--json`, an undo
//! point if it asks for one, and its place in `--help` and `capabilities`.

use std::process::ExitCode;
use std::sync::OnceLock;

use clap::{ArgMatches, Command, CommandFactory};

use crate::capabilities::{self, CommandSpec, ContractError, DryRun, ErrorCode};
use crate::undo;

/// A program to [`start`](crate::start).
#[derive(Clone, Copy)]
pub struct Program {
    /// What `--version` calls it, and the command that `completions` completes.
    pub name: &'static str,
    /// What `--version` prints after the name.
    pub version: &'static str,
    /// Added commands, and replacements of the built-in commands they are named after.
    pub extensions: &'static [Extension],
}

impl Program {
    /// `yonk` itself.
    pub const YONK: Program = Program {
        name: "yonk",
        version: crate::VERSION,
        extensions: &[],
    };
}

/// One top-level command.
pub struct Extension {
    /// Its name, help and arguments. The name of a built-in command replaces that command.
    pub command: fn() -> Command,
    /// Its contract, as `yonk capabilities` lists it: one entry for each command that runs
    /// (`queue run` and `queue status`, say). A command without an entry refuses to run.
    pub specs: &'static [CommandSpec],
    /// Record an undo point first, so that `yonk undo` can take the command back.
    pub undo: bool,
    /// Runs it. An error is reported like a built-in command's, with exit code 2.
    pub run: fn(&Call) -> anyhow::Result<ExitCode>,
}

/// How an [`Extension`] was called.
pub struct Call<'a> {
    /// The command's own arguments.
    pub args: &'a ArgMatches,
    /// `--dry-run` was given: write nothing. Never set for a command whose contract
    /// says [`DryRun::Refused`], which then does not run.
    pub dry_run: bool,
}

/// The built-in `verify`, for an extension that replaces it: its command line, to add
/// arguments to.
pub fn verify_command() -> Command {
    builtin("verify")
}

/// The same for `queue`. Its contracts are [`QUEUE_COMMANDS`](crate::QUEUE_COMMANDS).
pub fn queue_command() -> Command {
    builtin("queue")
}

fn builtin(name: &str) -> Command {
    let mut cli = crate::Cli::command();
    std::mem::take(cli.find_subcommand_mut(name).expect("a built-in command"))
}

/// Runs the built-in `verify` on the arguments of a command made from [`verify_command`].
pub fn builtin_verify(call: &Call) -> anyhow::Result<ExitCode> {
    crate::run_verify(call.args, call.dry_run)
}

/// Runs the built-in `queue` on the arguments of a command made from [`queue_command`].
pub fn builtin_queue(call: &Call) -> anyhow::Result<ExitCode> {
    crate::run_queue(call.args, call.dry_run)
}

static PROGRAM: OnceLock<Program> = OnceLock::new();

/// Sets what [`program`] returns. The first call wins.
pub(crate) fn set_program(program: Program) {
    let _ = PROGRAM.set(program);
}

/// The program that was started; `yonk` before that, as in unit tests.
pub(crate) fn program() -> &'static Program {
    PROGRAM.get().unwrap_or(&Program::YONK)
}

impl Program {
    /// The whole command line. A replacement keeps the place of the command it replaces.
    pub(crate) fn cli(&self) -> Command {
        let mut cli = crate::Cli::command();
        if self.name != Program::YONK.name {
            // Not `name`, which would also change the usage lines in `capabilities`.
            cli = cli.display_name(self.name).version(self.version);
        }
        for ext in self.extensions {
            let new = (ext.command)();
            let same = |c: &Command| c.get_name() == new.get_name();
            cli = if cli.get_subcommands().any(same) {
                cli.mut_subcommands(|old| if same(&old) { new.clone() } else { old })
            } else {
                cli.subcommand(new)
            };
        }
        cli
    }

    /// The extension that adds or replaces the top-level command `name`.
    fn extension(&self, name: &str) -> Option<&'static Extension> {
        self.extensions
            .iter()
            .find(|e| (e.command)().get_name() == name)
    }

    /// The contract of the command at this space-separated path. A replaced
    /// command has only its replacement's contracts.
    pub(crate) fn spec(&self, path: &str) -> Option<&'static CommandSpec> {
        let top = path.split(' ').next().unwrap_or_default();
        match self.extension(top) {
            Some(ext) => ext.specs.iter().find(|s| s.name == path),
            None => capabilities::spec(path),
        }
    }

    /// Runs the extension that `matches` names; `None` for a built-in command.
    pub(crate) fn run(&self, matches: &ArgMatches) -> Option<anyhow::Result<ExitCode>> {
        let (name, args) = matches.subcommand()?;
        let ext = self.extension(name)?;
        Some(self.run_extension(ext, name, args, matches.get_flag("dry_run")))
    }

    fn run_extension(
        &self,
        ext: &Extension,
        name: &str,
        args: &ArgMatches,
        dry_run: bool,
    ) -> anyhow::Result<ExitCode> {
        let mut path = name.to_string();
        let mut leaf = args;
        while let Some((sub, m)) = leaf.subcommand() {
            path = format!("{path} {sub}");
            leaf = m;
        }
        let Some(spec) = self.spec(&path) else {
            return Err(ContractError {
                code: ErrorCode::Failed,
                message: format!("`{} {path}` has no contract in its extension", self.name),
            }
            .into());
        };
        if dry_run && spec.dry_run == DryRun::Refused {
            return Err(capabilities::refuse(&path, spec.dry_run_note));
        }
        let op = if ext.undo && !dry_run {
            undo::record(name)
        } else {
            None
        };
        let result = (ext.run)(&Call { args, dry_run });
        undo::after(op);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::{Arg, ArgAction};

    const OK: &[(u8, &str)] = &[(0, "success")];

    const fn contract(name: &'static str, dry_run: DryRun) -> CommandSpec {
        CommandSpec {
            name,
            writes: "",
            dry_run,
            dry_run_note: "a note",
            exit_codes: OK,
            example: &[],
        }
    }

    /// Exits with 10, or 11 with `--dry-run`, plus 20 with `--loud`.
    fn hello(call: &Call) -> anyhow::Result<ExitCode> {
        let loud = call.args.subcommand().is_none() && call.args.get_flag("loud");
        Ok(ExitCode::from(
            10 + u8::from(call.dry_run) + 20 * u8::from(loud),
        ))
    }

    const HELLO: Extension = Extension {
        command: || {
            Command::new("hello")
                .about("Say hello")
                .arg(Arg::new("loud").long("loud").action(ArgAction::SetTrue))
        },
        specs: &[contract("hello", DryRun::NoOp)],
        undo: false,
        run: hello,
    };
    /// Replaces a command with subcommands (`queue`) by one with others.
    const QUEUE: Extension = Extension {
        command: || {
            Command::new("queue")
                .about("Another queue")
                .subcommand_required(true)
                .subcommand(Command::new("go"))
                .subcommand(Command::new("forgotten"))
        },
        specs: &[contract("queue go", DryRun::Refused)],
        undo: false,
        run: hello,
    };
    const MINE: Program = Program {
        name: "mine",
        version: "7 (yonk too)",
        extensions: &[HELLO, QUEUE],
    };

    fn names(cli: &Command) -> Vec<String> {
        cli.get_subcommands()
            .map(|c| c.get_name().to_string())
            .collect()
    }

    /// `None` when the command is built in, so nothing ran.
    type Outcome<T> = Option<Result<T, ErrorCode>>;

    fn run(program: &Program, argv: &[&str]) -> Outcome<ExitCode> {
        let argv = std::iter::once("mine").chain(argv.iter().copied());
        let matches = program.cli().try_get_matches_from(argv).expect("parses");
        let result = program.run(&matches)?;
        Some(result.map_err(|e| capabilities::classify(&e)))
    }

    #[test]
    fn yonk_itself_is_unchanged() {
        let (plain, cli) = (crate::Cli::command(), Program::YONK.cli());
        assert_eq!(names(&cli), names(&plain));
        assert_eq!(cli.render_version(), plain.render_version());
        assert_eq!(
            cli.render_version(),
            format!("yonk {}\n", env!("CARGO_PKG_VERSION"))
        );
    }

    #[test]
    fn a_command_is_added_at_the_end_and_a_replacement_keeps_its_place() {
        let cli = MINE.cli();
        cli.clone().debug_assert();
        let mut want = names(&crate::Cli::command());
        want.push("hello".into());
        assert_eq!(names(&cli), want);
        assert_eq!(cli.render_version(), "mine 7 (yonk too)\n");
        let queue = cli.find_subcommand("queue").expect("queue");
        assert_eq!(names(queue), ["go", "forgotten"]);
    }

    #[test]
    fn only_extensions_run_here_and_as_their_contract_says() {
        let table: &[(&[&str], Outcome<u8>)] = &[
            (&["who"], None),
            (&["hello"], Some(Ok(10))),
            (&["hello", "--loud"], Some(Ok(30))),
            (&["hello", "--dry-run"], Some(Ok(11))),
            (&["--dry-run", "hello"], Some(Ok(11))),
            (&["queue", "go"], Some(Ok(10))),
            (
                &["queue", "go", "--dry-run"],
                Some(Err(ErrorCode::DryRunUnsupported)),
            ),
            (&["queue", "forgotten"], Some(Err(ErrorCode::Failed))),
        ];
        for (argv, want) in table {
            let want = want.map(|w| w.map(ExitCode::from));
            assert_eq!(
                format!("{:?}", run(&MINE, argv)),
                format!("{want:?}"),
                "{argv:?}"
            );
        }
        assert!(run(&Program::YONK, &["queue", "status"]).is_none());
    }

    #[test]
    fn capabilities_list_the_extensions_and_not_what_they_replace() {
        let doc = capabilities::document(&MINE);
        let listed: Vec<&str> = doc["commands"]
            .as_array()
            .expect("commands")
            .iter()
            .filter_map(|c| c["name"].as_str())
            .collect();
        assert_eq!(listed.last(), Some(&"hello"));
        let queue: Vec<_> = listed.iter().filter(|n| n.starts_with("queue")).collect();
        assert_eq!(queue, [&"queue go"]);
        let hello = &doc["commands"][listed.len() - 1];
        assert_eq!(hello["about"], "Say hello");
        assert_eq!(hello["usage"], "yonk hello [OPTIONS]");
        assert!(hello["flags"]
            .as_array()
            .expect("flags")
            .contains(&"--loud".into()));
    }
}
