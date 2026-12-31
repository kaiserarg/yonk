//! `yonk completions <shell>`: print a shell completion script (bead yonk-94w).
//!
//! The script is generated from the clap definition of the CLI, so it always
//! matches the binary that prints it. Installs (Homebrew, npm, a shell profile)
//! write it to the shell's completion directory, for example
//! `yonk completions zsh > "${fpath[1]}/_yonk"`.
//!
//! Supported shells: bash, zsh, fish and PowerShell. Any other value is a clap
//! usage error (exit 2), never a panic. Read-only: it only writes to stdout.

use std::io::Write;
use std::process::ExitCode;

use anyhow::{Context, Result};
use clap::{Args, ValueEnum};
use clap_complete::Shell as ClapShell;

/// A shell yonk can print completions for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Shell {
    Bash,
    Zsh,
    Fish,
    #[value(name = "powershell", alias = "pwsh")]
    Powershell,
}

impl Shell {
    fn generator(self) -> ClapShell {
        match self {
            Shell::Bash => ClapShell::Bash,
            Shell::Zsh => ClapShell::Zsh,
            Shell::Fish => ClapShell::Fish,
            Shell::Powershell => ClapShell::PowerShell,
        }
    }
}

#[derive(Args, Debug)]
pub struct CompletionsArgs {
    /// The shell: bash, zsh, fish or powershell.
    #[arg(value_enum)]
    pub shell: Shell,
}

/// Write the completion script for `shell` to `out`.
pub fn generate(shell: Shell, out: &mut dyn Write) {
    let program = crate::extend::program();
    clap_complete::generate(shell.generator(), &mut program.cli(), program.name, out);
}

pub fn run(args: CompletionsArgs) -> Result<ExitCode> {
    let mut buf = Vec::new();
    generate(args.shell, &mut buf);
    let mut stdout = std::io::stdout().lock();
    match stdout.write_all(&buf).and_then(|()| stdout.flush()) {
        // `yonk completions bash | head` closed the pipe early: not an error.
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => {}
        other => other.context("writing the completion script to stdout")?,
    }
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    fn script(shell: Shell) -> String {
        let mut buf = Vec::new();
        generate(shell, &mut buf);
        String::from_utf8(buf).expect("completion script is UTF-8")
    }

    #[test]
    fn every_shell_names_real_subcommands() {
        for shell in [Shell::Bash, Shell::Zsh, Shell::Fish, Shell::Powershell] {
            let out = script(shell);
            assert!(!out.trim().is_empty(), "{shell:?}: empty script");
            assert!(out.contains("yonk"), "{shell:?}: does not name yonk");
            for sub in ["setup", "claim", "who", "stats", "completions"] {
                assert!(out.contains(sub), "{shell:?}: no `{sub}` in the script");
            }
        }
    }

    #[test]
    fn parses_each_shell_name() {
        for (name, shell) in [
            ("bash", Shell::Bash),
            ("zsh", Shell::Zsh),
            ("fish", Shell::Fish),
            ("powershell", Shell::Powershell),
            ("pwsh", Shell::Powershell),
        ] {
            let cli = crate::Cli::try_parse_from(["yonk", "completions", name])
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            match cli.command {
                crate::Cmd::Completions(a) => assert_eq!(a.shell, shell, "{name}"),
                _ => panic!("{name}: not the completions command"),
            }
        }
    }

    #[test]
    fn unknown_or_missing_shell_is_a_clap_error() {
        for argv in [
            &["yonk", "completions", "tcsh"][..],
            &["yonk", "completions", ""][..],
            &["yonk", "completions"][..],
        ] {
            let err = match crate::Cli::try_parse_from(argv) {
                Ok(_) => panic!("{argv:?} parsed"),
                Err(e) => e,
            };
            assert_eq!(err.exit_code(), 2, "{argv:?}");
        }
    }
}
