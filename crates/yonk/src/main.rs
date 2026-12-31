//! The `yonk` command. All of it is in the library beside this file.

fn main() -> std::process::ExitCode {
    yonk::start(yonk::Program::YONK)
}
