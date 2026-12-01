//! Runs only advance while the desktop app's job workers run. The app holds a lock beside its
//! database for as long as it is open and records how to start it, so the CLI, MCP and A2A can
//! start it when an agent queues, resumes or reviews a run. The operating system releases the
//! lock when the app exits or crashes, so it never goes stale.

use std::{
    fs::{self, File, OpenOptions},
    io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const LOCK: &str = "app.lock";
const LAUNCH: &str = "app-launch";
const START_TIMEOUT: Duration = Duration::from_secs(60);

/// Operations that move a run forward, which only happens while the app runs.
pub(crate) const MOVES_A_RUN: &[&str] = &[
    "enqueue_video_draft",
    "replay_generation",
    "control_generation",
    "review_production_result",
    "review_preview_formats",
    "review_supplemental_items",
];

/// Held by the desktop app while it runs. Dropping it releases the lock.
pub struct AppPresence(#[allow(dead_code)] File);

/// Takes the lock beside the app's database and records `launch` as the way to start the app.
/// Returns `None` when another instance already holds it.
pub fn hold_app_presence(data_dir: &Path, launch: &Path) -> io::Result<Option<AppPresence>> {
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(data_dir.join(LOCK))?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(fs::TryLockError::WouldBlock) => return Ok(None),
        Err(fs::TryLockError::Error(error)) => return Err(error),
    }
    fs::write(data_dir.join(LAUNCH), launch.as_os_str().as_encoded_bytes())?;
    Ok(Some(AppPresence(lock)))
}

/// How to start this app again: the AppImage file rather than its temporary mount, the `.app`
/// bundle on macOS, or the executable itself.
pub fn app_launch_path() -> io::Result<PathBuf> {
    if let Some(image) = std::env::var_os("APPIMAGE").map(PathBuf::from)
        && image.is_absolute()
    {
        return Ok(image);
    }
    let executable = std::env::current_exe()?;
    if cfg!(target_os = "macos")
        && let Some(bundle) = executable
            .ancestors()
            .find(|path| path.extension().is_some_and(|extension| extension == "app"))
    {
        return Ok(bundle.to_path_buf());
    }
    Ok(executable)
}

fn is_running(data_dir: &Path) -> io::Result<bool> {
    let Ok(lock) = File::open(data_dir.join(LOCK)) else {
        return Ok(false);
    };
    match lock.try_lock_shared() {
        Ok(()) => Ok(false),
        Err(fs::TryLockError::WouldBlock) => Ok(true),
        Err(fs::TryLockError::Error(error)) => Err(error),
    }
}

/// Starts the desktop app if `database` is the app's own and the app is not running, then waits
/// until its workers hold the lock. Other databases (tests, copies, a fresh `create`) have no
/// recorded launch path and are left alone.
pub fn ensure_app_running(database: &Path) -> io::Result<()> {
    let Some(data_dir) = database.parent() else {
        return Ok(());
    };
    let Ok(launch) = fs::read(data_dir.join(LAUNCH)) else {
        return Ok(());
    };
    if is_running(data_dir)? {
        return Ok(());
    }
    // SAFETY: the app wrote these bytes from an OsStr on this same system.
    let launch = PathBuf::from(unsafe { std::ffi::OsString::from_encoded_bytes_unchecked(launch) });
    start(&launch).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("Arrumo is not running and could not be started from {}: {error}. Open it, then try again", launch.display()),
        )
    })?;
    let started = Instant::now();
    while started.elapsed() < START_TIMEOUT {
        thread::sleep(Duration::from_millis(250));
        if is_running(data_dir)? {
            return Ok(());
        }
    }
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        "Arrumo was started but did not open within a minute. Open it, then try again",
    ))
}

fn start(launch: &Path) -> io::Result<()> {
    let mut command = if cfg!(target_os = "macos") && launch.extension().is_some_and(|e| e == "app")
    {
        let mut open = Command::new("open");
        // Opens without taking focus from whoever is working.
        open.arg("-g").arg(launch);
        open
    } else {
        Command::new(launch)
    };
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Its own process group, so closing the agent's terminal or MCP session leaves it open.
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    command.spawn().map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_held_lock_reads_as_running_and_releases_on_drop() {
        let folder = tempfile::tempdir().unwrap();
        let presence = hold_app_presence(folder.path(), Path::new("/opt/arrumo")).unwrap();
        assert!(presence.is_some());
        assert!(is_running(folder.path()).unwrap());
        assert!(
            hold_app_presence(folder.path(), Path::new("/opt/arrumo"))
                .unwrap()
                .is_none()
        );
        drop(presence);
        assert!(!is_running(folder.path()).unwrap());
    }

    #[test]
    fn a_database_without_a_recorded_app_is_left_alone() {
        let folder = tempfile::tempdir().unwrap();
        ensure_app_running(&folder.path().join("workspaces.sqlite")).unwrap();
        assert!(!folder.path().join(LOCK).exists());
    }

    #[test]
    fn a_running_app_is_not_started_again() {
        let folder = tempfile::tempdir().unwrap();
        let _presence = hold_app_presence(folder.path(), Path::new("/no/such/arrumo")).unwrap();
        ensure_app_running(&folder.path().join("workspaces.sqlite")).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_closed_app_is_started_and_waited_for() {
        use std::os::unix::fs::PermissionsExt;
        let folder = tempfile::tempdir().unwrap();
        let data = folder.path().join("data");
        fs::create_dir(&data).unwrap();
        // Stands in for the app: takes the lock with flock(1), as the app does, and stays open.
        let app = folder.path().join("arrumo");
        fs::write(
            &app,
            format!(
                "#!/bin/sh\nexec flock {} sleep 5\n",
                data.join(LOCK).display()
            ),
        )
        .unwrap();
        fs::set_permissions(&app, fs::Permissions::from_mode(0o755)).unwrap();
        drop(hold_app_presence(&data, &app).unwrap());
        assert!(!is_running(&data).unwrap());
        ensure_app_running(&data.join("workspaces.sqlite")).unwrap();
        assert!(is_running(&data).unwrap());
    }

    #[test]
    fn an_app_that_cannot_start_says_so() {
        let folder = tempfile::tempdir().unwrap();
        drop(hold_app_presence(folder.path(), Path::new("/no/such/arrumo")).unwrap());
        let error = ensure_app_running(&folder.path().join("workspaces.sqlite")).unwrap_err();
        assert!(
            error.to_string().contains("could not be started"),
            "{error}"
        );
    }
}
