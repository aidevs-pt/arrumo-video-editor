//! Brings the window back when the process drawing its page stops. The page holds no work of its
//! own: runs, renders and settings live in this process and the database, so reloading it loses
//! at most a form being filled. Each stop is reported with what stopped and why, since the crash
//! reporter's own report says neither.
//!
//! Windows reports which WebView2 process ended, Linux why WebKit's web process ended, and macOS
//! only that WebKit's content process ended.

use std::{
    collections::{HashMap, VecDeque},
    sync::Mutex,
    time::{Duration, Instant},
};

use tauri::{
    Manager, Runtime, Url, Webview,
    plugin::{Builder, TauriPlugin},
};

/// The process that stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
// Only WebView2 tells frames, its browser process and helpers apart.
#[cfg_attr(not(windows), allow(dead_code))]
pub enum Failure {
    /// The page's own process.
    Page,
    /// A process drawing a frame inside the page, such as a plugin panel.
    Frame,
    /// The browser process behind the page; the page cannot come back without it.
    Browser,
    /// A helper the web engine restarts by itself, such as its graphics process.
    Helper,
    /// The page stopped answering but still runs, or it was closed on purpose.
    Other,
}

impl Failure {
    fn name(self) -> &'static str {
        match self {
            Failure::Page => "page",
            Failure::Frame => "frame",
            Failure::Browser => "browser",
            Failure::Helper => "helper",
            Failure::Other => "other",
        }
    }
}

/// What the app does about a stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Loads the page again where it was.
    Reload,
    /// Opens the home page, in case the page it was on is what keeps stopping.
    Home,
    /// Starts Arrumo again; runs that were rendering continue after it opens.
    Restart,
    /// Nothing to do: the web engine recovers by itself.
    Nothing,
    /// The page stopped too often to keep bringing it back.
    GiveUp,
}

impl Action {
    fn name(self) -> &'static str {
        match self {
            Action::Reload => "reload",
            Action::Home => "home",
            Action::Restart => "restart",
            Action::Nothing => "none",
            Action::GiveUp => "gave-up",
        }
    }
}

/// How many recoveries count as a loop, and over how long.
const LOOP: usize = 3;
const LOOP_WINDOW: Duration = Duration::from_secs(120);

/// Chooses what to do about `failure`, given how many recoveries happened within [`LOOP_WINDOW`].
pub fn action(failure: Failure, recent: usize) -> Action {
    match failure {
        Failure::Helper | Failure::Other => Action::Nothing,
        _ if recent > LOOP => Action::GiveUp,
        // A page that stopped this often may be stopping because of where it is.
        _ if recent == LOOP => Action::Home,
        Failure::Page | Failure::Frame => Action::Reload,
        Failure::Browser => Action::Restart,
    }
}

/// When recent recoveries happened.
#[derive(Default)]
struct Recoveries(Mutex<VecDeque<Instant>>);

impl Recoveries {
    /// Chooses the action for `failure` and counts it when it brings the page back.
    fn decide(&self, failure: Failure, now: Instant) -> Action {
        let mut times = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        while times
            .front()
            .is_some_and(|time| now.duration_since(*time) > LOOP_WINDOW)
        {
            times.pop_front();
        }
        let action = action(failure, times.len());
        if matches!(action, Action::Reload | Action::Home | Action::Restart) {
            times.push_back(now);
        }
        action
    }
}

/// Each webview's home page, from the last page it loaded: a stopped page no longer knows where
/// it was.
#[derive(Default)]
struct HomePages(Mutex<HashMap<String, Url>>);

/// Watches every page Arrumo opens.
pub fn plugin<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("web-recovery")
        .setup(|app, _| {
            app.manage(Recoveries::default());
            app.manage(HomePages::default());
            Ok(())
        })
        .on_webview_ready(|webview| platform::watch(&webview))
        .on_page_load(|webview, payload| {
            let mut home = payload.url().clone();
            home.set_path("/");
            home.set_query(None);
            home.set_fragment(None);
            if let Some(pages) = webview.try_state::<HomePages>() {
                pages
                    .0
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .insert(webview.label().to_owned(), home);
            }
        })
        .build()
}

/// Reports a stop of `webview`'s web content and brings the page back if it can.
pub fn recover<R: Runtime>(
    webview: &Webview<R>,
    failure: Failure,
    reason: &str,
    exit_code: Option<i32>,
) {
    let action = webview
        .try_state::<Recoveries>()
        .map_or(Action::Nothing, |recoveries| {
            recoveries.decide(failure, Instant::now())
        });
    if failure != Failure::Other {
        report(failure, reason, exit_code, action);
    }
    if matches!(action, Action::Nothing | Action::GiveUp) {
        return;
    }
    // A close question the old page was showing can never be answered there.
    crate::close_guard::forget_question(webview.app_handle());
    // Recovering inside the web engine's own notification would re-enter it.
    let webview = webview.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(500));
        let result = match action {
            Action::Reload => webview.reload(),
            Action::Home => match home_page(&webview) {
                Some(home) => webview.navigate(home),
                None => webview.reload(),
            },
            Action::Restart => webview.app_handle().restart(),
            Action::Nothing | Action::GiveUp => Ok(()),
        };
        if let Err(error) = result {
            eprintln!("Arrumo could not bring its window back: {error}");
        }
    });
}

fn home_page<R: Runtime>(webview: &Webview<R>) -> Option<Url> {
    let pages = webview.try_state::<HomePages>()?;
    let pages = pages
        .0
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    pages.get(webview.label()).cloned()
}

fn report(failure: Failure, reason: &str, exit_code: Option<i32>, action: Action) {
    if arrumo_workspaces::crash_dsn().is_none() {
        return;
    }
    sentry::with_scope(
        |scope| {
            scope.set_tag("area", "window");
            scope.set_tag("webview.process", failure.name());
            scope.set_tag("webview.reason", reason);
            scope.set_tag("webview.recovery", action.name());
            if let Some(code) = exit_code {
                scope.set_tag("webview.exit_code", code);
            }
            scope.set_fingerprint(Some(&["webview-process", failure.name(), reason]));
        },
        || {
            sentry::capture_message(
                &format!("The window's {} process stopped ({reason})", failure.name()),
                if action == Action::Nothing {
                    sentry::Level::Warning
                } else {
                    sentry::Level::Error
                },
            )
        },
    );
}

#[cfg(windows)]
mod platform {
    use tauri::{Runtime, Webview};
    use webview2_com::{
        Microsoft::Web::WebView2::Win32::{
            COREWEBVIEW2_PROCESS_FAILED_KIND,
            COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED,
            COREWEBVIEW2_PROCESS_FAILED_KIND_FRAME_RENDER_PROCESS_EXITED,
            COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED,
            COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE,
            COREWEBVIEW2_PROCESS_FAILED_REASON, COREWEBVIEW2_PROCESS_FAILED_REASON_CRASHED,
            COREWEBVIEW2_PROCESS_FAILED_REASON_LAUNCH_FAILED,
            COREWEBVIEW2_PROCESS_FAILED_REASON_OUT_OF_MEMORY,
            COREWEBVIEW2_PROCESS_FAILED_REASON_PROFILE_DELETED,
            COREWEBVIEW2_PROCESS_FAILED_REASON_TERMINATED,
            COREWEBVIEW2_PROCESS_FAILED_REASON_UNRESPONSIVE, ICoreWebView2ProcessFailedEventArgs,
            ICoreWebView2ProcessFailedEventArgs2,
        },
        ProcessFailedEventHandler,
    };
    use windows_core::Interface;

    use super::{Failure, recover};

    pub(super) fn watch<R: Runtime>(webview: &Webview<R>) {
        let target = webview.clone();
        let _ = webview.with_webview(move |platform| {
            let handler = ProcessFailedEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    failed(&target, &args);
                }
                Ok(())
            }));
            // SAFETY: the controller belongs to this webview, and the call runs on its thread.
            unsafe {
                if let Ok(core) = platform.controller().CoreWebView2() {
                    let mut token = 0;
                    let _ = core.add_ProcessFailed(&handler, &mut token);
                }
            }
        });
    }

    fn failed<R: Runtime>(webview: &Webview<R>, args: &ICoreWebView2ProcessFailedEventArgs) {
        let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
        // SAFETY: `args` is the live event argument WebView2 passed to this handler.
        if unsafe { args.ProcessFailedKind(&mut kind) }.is_err() {
            return;
        }
        let failure = match kind {
            COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED => Failure::Page,
            COREWEBVIEW2_PROCESS_FAILED_KIND_FRAME_RENDER_PROCESS_EXITED => Failure::Frame,
            COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED => Failure::Browser,
            COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE => Failure::Other,
            _ => Failure::Helper,
        };
        let (mut reason, mut exit_code) = ("unknown", None);
        if let Ok(args) = args.cast::<ICoreWebView2ProcessFailedEventArgs2>() {
            let mut value = COREWEBVIEW2_PROCESS_FAILED_REASON::default();
            // SAFETY: as above.
            if unsafe { args.Reason(&mut value) }.is_ok() {
                reason = match value {
                    COREWEBVIEW2_PROCESS_FAILED_REASON_CRASHED => "crashed",
                    COREWEBVIEW2_PROCESS_FAILED_REASON_OUT_OF_MEMORY => "out-of-memory",
                    COREWEBVIEW2_PROCESS_FAILED_REASON_LAUNCH_FAILED => "launch-failed",
                    COREWEBVIEW2_PROCESS_FAILED_REASON_TERMINATED => "terminated",
                    COREWEBVIEW2_PROCESS_FAILED_REASON_UNRESPONSIVE => "unresponsive",
                    COREWEBVIEW2_PROCESS_FAILED_REASON_PROFILE_DELETED => "profile-deleted",
                    _ => "unexpected",
                };
            }
            let mut code = 0;
            // SAFETY: as above.
            if unsafe { args.ExitCode(&mut code) }.is_ok() {
                exit_code = Some(code);
            }
        }
        recover(webview, failure, reason, exit_code);
    }
}

#[cfg(any(
    target_os = "linux",
    target_os = "dragonfly",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd"
))]
mod platform {
    use tauri::{Runtime, Webview};
    use webkit2gtk::{WebProcessTerminationReason, WebViewExt};

    use super::{Failure, recover};

    pub(super) fn watch<R: Runtime>(webview: &Webview<R>) {
        let target = webview.clone();
        let _ = webview.with_webview(move |platform| {
            platform
                .inner()
                .connect_web_process_terminated(move |_, reason| {
                    let (failure, reason) = match reason {
                        WebProcessTerminationReason::Crashed => (Failure::Page, "crashed"),
                        WebProcessTerminationReason::ExceededMemoryLimit => {
                            (Failure::Page, "out-of-memory")
                        }
                        WebProcessTerminationReason::TerminatedByApi => {
                            (Failure::Other, "terminated")
                        }
                        _ => (Failure::Page, "unexpected"),
                    };
                    recover(&target, failure, reason, None);
                });
        });
    }
}

/// macOS hears of a stopped page through the builder's hook instead (see `main`).
#[cfg(not(any(
    windows,
    target_os = "linux",
    target_os = "dragonfly",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd"
)))]
mod platform {
    pub(super) fn watch<R: tauri::Runtime>(_: &tauri::Webview<R>) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stopped_page_reloads_and_helpers_recover_by_themselves() {
        assert_eq!(action(Failure::Page, 0), Action::Reload);
        assert_eq!(action(Failure::Frame, 0), Action::Reload);
        assert_eq!(action(Failure::Browser, 0), Action::Restart);
        assert_eq!(action(Failure::Helper, 0), Action::Nothing);
        assert_eq!(action(Failure::Other, 0), Action::Nothing);
    }

    #[test]
    fn a_page_that_keeps_stopping_goes_home_once_then_stays_down() {
        let recoveries = Recoveries::default();
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        assert_eq!(recoveries.decide(Failure::Page, at(0)), Action::Reload);
        assert_eq!(recoveries.decide(Failure::Page, at(10)), Action::Reload);
        assert_eq!(recoveries.decide(Failure::Page, at(20)), Action::Reload);
        assert_eq!(recoveries.decide(Failure::Page, at(30)), Action::Home);
        assert_eq!(recoveries.decide(Failure::Browser, at(40)), Action::GiveUp);
        // Helpers neither recover nor count.
        assert_eq!(recoveries.decide(Failure::Helper, at(45)), Action::Nothing);
        // Once the earlier stops are old, the page comes back again.
        assert_eq!(recoveries.decide(Failure::Page, at(200)), Action::Reload);
    }
}
