//! Windows command files in front of an agent's program.
//!
//! npm installs a package's program on Windows as a command file (`agent.cmd`) that starts the
//! real program, or `node` with the package's script. A command file runs through `cmd.exe`,
//! which takes 8,191 characters on one line. An agent given a question's JSON Schema as an
//! argument needs more than that for the larger questions, so such a run starts what the command
//! file would start, where Windows takes 32,767 characters.
//!
//! Only the two files npm writes are read this way. Any other command file keeps being started
//! as it is, and a run whose arguments cannot fit it fails with what the creator can do.

use std::{
    ffi::OsString,
    fs,
    io::Read,
    path::{Path, PathBuf},
};

/// Arguments up to this long go through a command file as they always have. Quoting them for
/// `cmd.exe` makes them longer, so this stays well under its limit.
const FITS_A_COMMAND_FILE: usize = 4_000;
/// `cmd.exe` takes no more on one line: arguments this long never reach the program behind a
/// command file.
const COMMAND_LINE_LIMIT: usize = 8_191;
/// npm's command files are a few hundred bytes.
const MAX_COMMAND_FILE: u64 = 16 * 1024;

pub(crate) const TOO_LONG: &str = "The agent is installed as a Windows command file, which cannot take a question this long. \
     Install it with its own installer, or choose its program in Settings › Agent, then retry";

/// What an agent run starts: the program, and the arguments that go before the run's own.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Start {
    pub program: PathBuf,
    pub leading: Vec<OsString>,
}

impl Start {
    /// The run's arguments after the ones the program needs first.
    pub(crate) fn with(&self, args: Vec<OsString>) -> Vec<OsString> {
        self.leading.iter().cloned().chain(args).collect()
    }
}

/// What to start for `executable` with these arguments: itself, unless it is a command file the
/// arguments may not fit and npm wrote it, in which case what it starts.
pub(crate) fn start(executable: PathBuf, args: &[OsString]) -> Result<Start, &'static str> {
    let itself = |program| Start {
        program,
        leading: Vec::new(),
    };
    let length: usize = args.iter().map(|arg| arg.len() + 1).sum();
    if !is_command_file(&executable) || length <= FITS_A_COMMAND_FILE {
        return Ok(itself(executable));
    }
    match target(&executable) {
        Some(start) => Ok(start),
        None if length >= COMMAND_LINE_LIMIT => Err(TOO_LONG),
        None => Ok(itself(executable)),
    }
}

fn is_command_file(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            extension.eq_ignore_ascii_case("cmd") || extension.eq_ignore_ascii_case("bat")
        })
}

/// What a command file written by npm starts, when that is still where the file says.
fn target(command_file: &Path) -> Option<Start> {
    let folder = command_file.parent()?;
    let mut text = String::new();
    fs::File::open(command_file)
        .ok()?
        .take(MAX_COMMAND_FILE)
        .read_to_string(&mut text)
        .ok()?;
    let beside = |relative: &str| {
        let path = relative
            .split('\\')
            .fold(folder.to_path_buf(), |path, part| path.join(part));
        path.is_file().then_some(path)
    };
    match npm_target(&text)? {
        NpmTarget::Program(relative) => Some(Start {
            program: beside(relative)?,
            leading: Vec::new(),
        }),
        NpmTarget::Script(relative) => {
            let script = beside(relative)?;
            // The command file's own order: the `node.exe` beside it, then the one on the PATH.
            let node = beside("node.exe").or_else(|| {
                crate::agent_cli::find_program("node").filter(|node| !is_command_file(node))
            })?;
            Some(Start {
                program: node,
                leading: vec![script.into()],
            })
        }
    }
}

/// What one of npm's command files starts, as a path from the file's folder.
#[derive(Debug, PartialEq, Eq)]
enum NpmTarget<'a> {
    /// The package's own program.
    Program(&'a str),
    /// A script of the package, for `node`.
    Script(&'a str),
}

/// The lines every command file of npm starts with.
const HEAD: [&str; 8] = [
    "@ECHO off",
    "GOTO start",
    ":find_dp0",
    "SET dp0=%~dp0",
    "EXIT /b",
    ":start",
    "SETLOCAL",
    "CALL :find_dp0",
];
/// The lines that pick `node` before a script is started.
const NODE: [&str; 8] = [
    "",
    "IF EXIST \"%dp0%\\node.exe\" (",
    "  SET \"_prog=%dp0%\\node.exe\"",
    ") ELSE (",
    "  SET \"_prog=node\"",
    "  SET PATHEXT=%PATHEXT:;.JS;=;%",
    ")",
    "",
];
const SCRIPT_LINE: &str =
    "endLocal & goto #_undefined_# 2>NUL || title %COMSPEC% & \"%_prog%\"  \"%dp0%\\";

/// Reads a command file exactly as npm writes it (its `cmd-shim`, for a program and for a script
/// run by `node`). Anything else, however close, is not read: guessing what a command file
/// starts would start the wrong thing.
fn npm_target(text: &str) -> Option<NpmTarget<'_>> {
    let lines: Vec<&str> = text.lines().collect();
    let target = match lines.strip_prefix(&HEAD)? {
        [line] => NpmTarget::Program(line.strip_prefix("\"%dp0%\\")?.strip_suffix("\"   %*")?),
        [node @ .., line] if node == NODE => {
            NpmTarget::Script(line.strip_prefix(SCRIPT_LINE)?.strip_suffix("\" %*")?)
        }
        _ => return None,
    };
    let (NpmTarget::Program(relative) | NpmTarget::Script(relative)) = target;
    // A path with a quote or a variable in it is not one npm wrote.
    (!relative.is_empty() && !relative.contains(['"', '%'])).then_some(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROGRAM: &str = include_str!("../tests/fixtures/command-files/npm-program.cmd");
    const SCRIPT: &str = include_str!("../tests/fixtures/command-files/npm-script.cmd");

    fn long(characters: usize) -> Vec<OsString> {
        vec!["x".repeat(characters).into()]
    }

    /// A folder with one of npm's command files and what it starts.
    fn installed(command_file: &str) -> (tempfile::TempDir, PathBuf) {
        let folder = tempfile::tempdir().unwrap();
        let package = folder.path().join("node_modules/inline-agent/bin");
        fs::create_dir_all(&package).unwrap();
        fs::write(package.join("agent.exe"), "").unwrap();
        fs::write(package.join("agent.js"), "").unwrap();
        let file = folder.path().join("agent.cmd");
        fs::write(&file, command_file).unwrap();
        (folder, file)
    }

    #[test]
    fn npms_command_files_name_what_they_start() {
        assert_eq!(
            npm_target(PROGRAM),
            Some(NpmTarget::Program(
                "node_modules\\inline-agent\\bin\\agent.exe"
            ))
        );
        assert_eq!(
            npm_target(SCRIPT),
            Some(NpmTarget::Script(
                "node_modules\\inline-agent\\bin\\agent.js"
            ))
        );
        // A checkout may have changed the line endings.
        assert_eq!(
            npm_target(&PROGRAM.replace("\r\n", "\n")),
            npm_target(PROGRAM)
        );
    }

    #[test]
    fn other_command_files_are_not_read() {
        for other in [
            "@echo off\r\npython \"%~dp0agent\" %*\r\n",
            // Another package manager's file for the same script.
            "@SETLOCAL\r\n@IF EXIST \"%~dp0\\node.exe\" (\r\n  \"%~dp0\\node.exe\"  \"%~dp0\\agent.js\" %*\r\n) ELSE (\r\n  node  \"%~dp0\\agent.js\" %*\r\n)\r\n",
            &PROGRAM.replace(
                "CALL :find_dp0",
                "CALL :find_dp0\r\nSET PATH=C:\\other;%PATH%",
            ),
            &PROGRAM.replace("agent.exe", "%OTHER%.exe"),
            &SCRIPT.replace("\"%_prog%\"", "\"%dp0%\\other.exe\""),
            "",
        ] {
            assert_eq!(npm_target(other), None, "{other}");
        }
    }

    #[test]
    fn a_program_and_short_arguments_start_as_they_are() {
        let (_folder, file) = installed(PROGRAM);
        let itself = |program: &Path| Start {
            program: program.to_path_buf(),
            leading: Vec::new(),
        };
        assert_eq!(start(file.clone(), &long(4_000 - 1)), Ok(itself(&file)));
        let program = file.with_extension("exe");
        assert_eq!(start(program.clone(), &long(30_000)), Ok(itself(&program)));
    }

    #[test]
    fn long_arguments_start_what_npms_command_file_starts() {
        let (folder, file) = installed(PROGRAM);
        let package = folder.path().join("node_modules/inline-agent/bin");
        assert_eq!(
            start(file, &long(14_000)),
            Ok(Start {
                program: package.join("agent.exe"),
                leading: Vec::new(),
            })
        );

        let (folder, file) = installed(SCRIPT);
        // The script's path is an argument, compared as text: built as the system writes it.
        let package = folder
            .path()
            .join("node_modules")
            .join("inline-agent")
            .join("bin");
        let node = folder.path().join("node.exe");
        fs::write(&node, "").unwrap();
        let started = start(file, &long(14_000)).unwrap();
        assert_eq!(
            started,
            Start {
                program: node,
                leading: vec![package.join("agent.js").into()],
            }
        );
        assert_eq!(
            started.with(vec!["answer".into()]),
            [package.join("agent.js").into_os_string(), "answer".into()]
        );
    }

    #[test]
    fn a_command_file_that_cannot_be_read_gets_what_may_fit_and_refuses_what_cannot() {
        let (_folder, file) = installed("@echo off\r\npython \"%~dp0agent\" %*\r\n");
        assert_eq!(
            start(file.clone(), &long(6_000)).map(|start| start.program),
            Ok(file.clone())
        );
        assert_eq!(start(file, &long(14_000)), Err(TOO_LONG));

        // npm's file, with its program gone.
        let (folder, file) = installed(PROGRAM);
        fs::remove_file(
            folder
                .path()
                .join("node_modules/inline-agent/bin/agent.exe"),
        )
        .unwrap();
        assert_eq!(start(file, &long(14_000)), Err(TOO_LONG));
    }
}
