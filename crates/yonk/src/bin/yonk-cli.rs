//! `yonk-cli`: runs the `yonk` installed next to it, with the same arguments.
//!
//! Only the PyPI wheel ships it (feature `pypi-alias`). The package there is
//! `yonk-cli`, because `yonk` is someone else's, and `uvx yonk-cli` runs the
//! executable named like the package.

use std::process::{Command, ExitCode};

fn main() -> ExitCode {
    let yonk = match std::env::current_exe().and_then(std::fs::canonicalize) {
        Ok(me) => me.with_file_name(format!("yonk{}", std::env::consts::EXE_SUFFIX)),
        Err(e) => {
            eprintln!("yonk-cli: cannot find its own path: {e}");
            return ExitCode::from(127);
        }
    };
    let mut cmd = Command::new(&yonk);
    cmd.args(std::env::args_os().skip(1));
    match run(&mut cmd) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("yonk-cli: cannot run {}: {e}", yonk.display());
            ExitCode::from(127)
        }
    }
}

/// Unix: become `yonk`, so signals and the exit status are its own.
#[cfg(unix)]
fn run(cmd: &mut Command) -> std::io::Result<ExitCode> {
    use std::os::unix::process::CommandExt;
    Err(cmd.exec())
}

#[cfg(not(unix))]
fn run(cmd: &mut Command) -> std::io::Result<ExitCode> {
    let status = cmd.status()?;
    // A code outside 0 to 255 (a Windows crash) must still read as a failure.
    Ok(ExitCode::from(
        status.code().map_or(1, |c| u8::try_from(c).unwrap_or(1)),
    ))
}
