//! Turning an error into the short answer a caller shows, without losing it for crash reports.
//! Every `map_err` that replaces an error picks one of these, so a cause is never dropped by
//! accident: [`OrReport::or_report`] for failures nobody should hit, [`because`] to keep the cause
//! inside a new message, and [`refused`] for expected answers such as invalid input.

use std::{
    borrow::Cow,
    collections::HashSet,
    error::Error,
    fmt, io,
    panic::Location,
    sync::{LazyLock, Mutex},
};

/// A message for whoever sees the failure, keeping the error that caused it as its source, so
/// crash reports show the cause while the message stays short.
#[derive(Debug)]
pub struct Failed {
    message: Cow<'static, str>,
    source: Box<dyn Error + Send + Sync>,
}

impl fmt::Display for Failed {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl Error for Failed {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(&*self.source as _)
    }
}

impl Failed {
    pub fn new(
        message: impl Into<Cow<'static, str>>,
        cause: impl Into<Box<dyn Error + Send + Sync>>,
    ) -> Self {
        Self {
            message: message.into(),
            source: cause.into(),
        }
    }
}

/// Keeps an error that cannot cross threads as a copy of its chain of messages and types.
pub fn copied(error: Box<dyn Error>) -> Box<dyn Error + Send + Sync> {
    let mut chain: Vec<&(dyn Error + 'static)> =
        crate::quiet_process::error_sources(&*error).collect();
    chain.reverse();
    let mut cause: Option<Box<Copied>> = None;
    for error in chain {
        cause = Some(Box::new(Copied {
            kind: crate::telemetry::error_kind(error),
            message: error.to_string(),
            source: cause,
        }));
    }
    cause.map_or_else(|| "unknown error".into(), |cause| cause as _)
}

/// A copy of an error that could not be kept itself.
struct Copied {
    kind: String,
    message: String,
    source: Option<Box<Copied>>,
}

impl fmt::Debug for Copied {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}({:?})", self.kind, self.message)
    }
}

impl fmt::Display for Copied {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl Error for Copied {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.source.as_deref().map(|source| source as _)
    }
}

/// For `map_err`: an [`io::Error`] that reads `message` and keeps the error as its cause.
pub fn because<E: Into<Box<dyn Error + Send + Sync>>>(
    message: impl Into<Cow<'static, str>>,
) -> impl FnOnce(E) -> io::Error {
    let message = message.into();
    move |error| io::Error::other(Failed::new(message, error))
}

/// [`because`] for errors that cannot cross threads, kept as a copy of their chain.
pub fn because_copied(
    message: impl Into<Cow<'static, str>>,
) -> impl FnOnce(Box<dyn Error>) -> io::Error {
    let message = message.into();
    move |error| io::Error::other(Failed::new(message, copied(error)))
}

/// For `map_err`: `error`, with the error it replaces kept as its cause.
pub fn caused<E: Into<Box<dyn Error + Send + Sync>>>(
    error: io::Error,
) -> impl FnOnce(E) -> io::Error {
    move |cause| io::Error::new(error.kind(), Failed::new(error.to_string(), cause))
}

/// For `map_err` on a lock that a panic left poisoned. The panic was reported already, and the
/// guard it carries cannot be kept.
pub fn poisoned<G>(message: &'static str) -> impl FnOnce(std::sync::PoisonError<G>) -> io::Error {
    move |_poisoned| io::Error::other(message)
}

/// For `map_err` on an expected answer, such as invalid input or an item that no longer exists:
/// the caller gets `answer`, and nothing is reported.
pub fn refused<E, A>(answer: A) -> impl FnOnce(E) -> A {
    move |_| answer
}

/// For `map_err` on locking the shared store: its lock is poisoned only after a panic, which was
/// reported already.
pub fn store_unavailable<G>(_: std::sync::PoisonError<G>) -> &'static str {
    "store_unavailable"
}

/// Reports an unexpected failure with its whole chain and returns a short code for the caller.
pub trait OrReport<T> {
    /// Returns `code` in place of the error, after reporting the error with where it happened,
    /// once per code and cause while the process runs.
    fn or_report(self, code: &'static str) -> Result<T, &'static str>;
}

impl<T, E: Into<Box<dyn Error>>> OrReport<T> for Result<T, E> {
    #[track_caller]
    fn or_report(self, code: &'static str) -> Result<T, &'static str> {
        let at = Location::caller();
        self.map_err(|error| {
            let error = error.into();
            if crate::telemetry::is_disk_full(&*error) {
                return DISK_FULL;
            }
            if crate::quiet_process::error_sources(&*error).any(|error| error.is::<EmptyFile>()) {
                return EMPTY_FILE;
            }
            report_code(code, &*error, at);
            code
        })
    }
}

/// What a command answers, in place of its own code, when the disk it writes to is full.
pub const DISK_FULL: &str = "The disk is full. Free up some space, then try again.";

/// What a command answers, in place of its own code, when a file it was given is empty.
pub const EMPTY_FILE: &str = "This file is empty. Choose a file with something in it.";

/// A file brought into Arrumo has no content, so there is nothing to keep.
#[derive(Debug)]
pub struct EmptyFile;

impl std::fmt::Display for EmptyFile {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("This file is empty")
    }
}

impl Error for EmptyFile {}

/// The code a command that runs the workspace's agent answers with: the agent's own problem, a
/// full disk, or `code`. Only failures nobody should hit are reported.
#[track_caller]
pub fn agent_failure(code: &'static str, error: &(dyn Error + 'static)) -> &'static str {
    use crate::agent_run::AgentRunError;
    if crate::telemetry::is_disk_full(error) {
        return DISK_FULL;
    }
    let agent = crate::quiet_process::error_sources(error)
        .find_map(|error| error.downcast_ref::<AgentRunError>());
    let answer = match agent {
        Some(AgentRunError::Unavailable) => return "agent_unavailable",
        // The creator can fix it, such as by signing the agent in: not a failure to report.
        Some(AgentRunError::NeedsCreator(_)) => return "agent_failed",
        Some(AgentRunError::TimedOut) => "agent_timed_out",
        Some(_) => "agent_failed",
        None => code,
    };
    report_code(answer, error, Location::caller());
    answer
}

/// For `map_err` where the caller answers with something other than a code, such as a protocol
/// error: reports the error like [`OrReport::or_report`] and returns `answer`.
#[track_caller]
pub fn report_as<E: Into<Box<dyn Error>>, A>(code: &'static str, answer: A) -> impl FnOnce(E) -> A {
    let at = Location::caller();
    move |error| {
        report_code(code, &*error.into(), at);
        answer
    }
}

/// The codes and causes already reported, so a screen that keeps asking sends one report.
static REPORTED: LazyLock<Mutex<HashSet<(String, String)>>> = LazyLock::new(Default::default);

fn report_code(code: &str, error: &(dyn Error + 'static), at: &Location<'_>) {
    if expected(error)
        || crate::telemetry::is_needs_setup(error)
        || crate::telemetry::is_disk_full(error)
    {
        return;
    }
    let cause = crate::telemetry::report_pattern(&crate::telemetry::root_cause(error));
    let first = REPORTED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert((code.to_owned(), cause));
    if first {
        let at = crate::quiet_process::place(at);
        crate::report_error("command", error, &[("command", code), ("at", &at)]);
    }
}

/// Answers that are not failures: a refusal the app wrote itself, input the store refused, a
/// name already taken, or a record that is gone, as when a screen asks for something just deleted.
fn expected(error: &(dyn Error + 'static)) -> bool {
    let refused = crate::quiet_process::error_sources(error).any(|error| {
        error
            .downcast_ref::<rusqlite::Error>()
            .is_some_and(|error| {
                matches!(
                    error,
                    rusqlite::Error::QueryReturnedNoRows | rusqlite::Error::InvalidQuery
                ) || matches!(
                    error.sqlite_error().map(|error| error.extended_code),
                    Some(
                        rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE
                            | rusqlite::ffi::SQLITE_CONSTRAINT_PRIMARYKEY
                    )
                )
            })
            || error
                .downcast_ref::<io::Error>()
                .is_some_and(|error| error.kind() == io::ErrorKind::InvalidInput)
    });
    refused
        || crate::quiet_process::error_sources(error)
            .last()
            .is_some_and(plain_message)
}

/// Whether an error is only a message, such as `Err("Name is too long".into())` or
/// `io::Error::other("…")`, with nothing from the system or a library beneath it: the app
/// refusing something on purpose.
fn plain_message(error: &(dyn Error + 'static)) -> bool {
    let error = match error.downcast_ref::<io::Error>() {
        Some(error) => match error.get_ref() {
            Some(inner) => inner as &dyn Error,
            None => return false,
        },
        None => error,
    };
    format!("{error:?}").starts_with('"')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_keeps_its_cause_behind_a_short_message() {
        let inner = io::Error::new(io::ErrorKind::PermissionDenied, "locked by another program");
        let error = Err::<(), _>(inner)
            .map_err(because("Could not save the subtitles"))
            .unwrap_err();
        assert_eq!(error.to_string(), "Could not save the subtitles");
        assert_eq!(
            crate::error_chain(&error),
            "Could not save the subtitles\nlocked by another program"
        );
        assert_eq!(
            Err::<(), _>(io::Error::other("bad")).map_err(refused("invalid_input")),
            Err("invalid_input")
        );
        assert_eq!(
            Err::<(), _>(rusqlite::Error::QueryReturnedNoRows).or_report("asset_failed"),
            Err("asset_failed")
        );
        assert!(expected(&rusqlite::Error::QueryReturnedNoRows));
        let refused_input = io::Error::new(io::ErrorKind::InvalidInput, "title too long");
        assert!(expected(&Failed::new("Could not save", refused_input)));
        assert!(expected(&Failed::new(
            "Could not save",
            "Use 144 to 2160 pixels"
        )));
        assert!(expected(&*Box::<dyn Error>::from("Name is too long")));
        assert!(expected(&io::Error::other(
            "The sound is too large for this provider"
        )));
        let missing = io::Error::from(io::ErrorKind::NotFound);
        assert!(!expected(&Failed::new("Could not start FFmpeg", missing)));
        let denied = io::Error::from_raw_os_error(13);
        assert!(!expected(&io::Error::other(Failed::new(
            "Could not save",
            denied
        ))));
        let broken = rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CONSTRAINT_FOREIGNKEY),
            None,
        );
        assert!(!expected(&broken));
        let taken = rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE),
            None,
        );
        assert!(expected(&taken));
    }

    #[test]
    fn a_full_disk_is_named_and_agent_problems_keep_their_codes() {
        // As a temporary folder on a full disk fails: the system error under a path.
        let full = io::Error::new(
            io::ErrorKind::StorageFull,
            Failed::new(
                "No space left on device (os error 28) at path \"/tmp/x\"",
                "full",
            ),
        );
        assert!(crate::telemetry::is_disk_full(&full));
        assert_eq!(
            Err::<(), _>(full).or_report("asset_description_failed"),
            Err(DISK_FULL)
        );
        let copied: Box<dyn Error> = io::Error::other(Failed::new(
            "Could not save the frame",
            copied(io::Error::other("No space left on device").into()),
        ))
        .into();
        assert_eq!(
            agent_failure("asset_description_failed", &*copied),
            DISK_FULL
        );
        let missing: Box<dyn Error> = crate::agent_run::AgentRunError::Unavailable.into();
        assert_eq!(
            agent_failure("asset_description_failed", &*missing),
            "agent_unavailable"
        );
        let refused: Box<dyn Error> = io::Error::new(
            io::ErrorKind::InvalidInput,
            "Choose 1 to 60 assets at a time",
        )
        .into();
        assert!(expected(&*refused));
        assert_eq!(
            agent_failure("asset_description_failed", &*refused),
            "asset_description_failed"
        );
        assert!(!crate::telemetry::is_disk_full(&*refused));
    }
}
