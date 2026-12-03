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

/// For `map_err`: an [`io::Error`] that reads `message` and keeps the error as its cause.
pub fn because<E: Into<Box<dyn Error + Send + Sync>>>(
    message: impl Into<Cow<'static, str>>,
) -> impl FnOnce(E) -> io::Error {
    let message = message.into();
    move |error| {
        io::Error::other(Failed {
            message,
            source: error.into(),
        })
    }
}

/// For `map_err` on an expected answer, such as invalid input or an item that no longer exists:
/// the caller gets `answer`, and nothing is reported.
pub fn refused<E, A>(answer: A) -> impl FnOnce(E) -> A {
    move |_| answer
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
            report_code(code, &*error.into(), at);
            code
        })
    }
}

/// The codes and causes already reported, so a screen that keeps asking sends one report.
static REPORTED: LazyLock<Mutex<HashSet<(String, String)>>> = LazyLock::new(Default::default);

fn report_code(code: &str, error: &(dyn Error + 'static), at: &Location<'_>) {
    if expected(error) {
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

/// Answers that are not failures: a record that is gone, as when a screen asks for something
/// just deleted.
fn expected(error: &(dyn Error + 'static)) -> bool {
    crate::quiet_process::error_sources(error).any(|error| {
        matches!(
            error.downcast_ref::<rusqlite::Error>(),
            Some(rusqlite::Error::QueryReturnedNoRows)
        )
    })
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
    }
}
