//! Starts the Python script that sits beside this program under the same name, with the same
//! arguments. Windows starts only programs and command files, and a command file takes about
//! 8 KB of arguments, less than one question's JSON Schema. A copy of this program named after a
//! test's script stands in for the script there. Only built with the `generation-tests` feature
//! and never part of a release.

use std::{
    env,
    process::{Command, ExitCode},
};

fn main() -> ExitCode {
    let python = if cfg!(windows) { "python" } else { "python3" };
    let script = match env::current_exe() {
        Ok(program) if program.extension().is_some() => program.with_extension(""),
        Ok(program) => {
            eprintln!(
                "{} needs an extension to tell it from its script",
                program.display()
            );
            return ExitCode::from(2);
        }
        Err(error) => {
            eprintln!("Could not tell where this program is: {error}");
            return ExitCode::from(2);
        }
    };
    match Command::new(python)
        .arg(&script)
        .args(env::args_os().skip(1))
        .status()
    {
        Ok(status) => ExitCode::from(
            status
                .code()
                .and_then(|code| u8::try_from(code).ok())
                .unwrap_or(1),
        ),
        Err(error) => {
            eprintln!("Could not start {python} for {}: {error}", script.display());
            ExitCode::from(2)
        }
    }
}
