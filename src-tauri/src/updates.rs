//! App updates from the signed GitHub releases. Builds without `ARRUMO_UPDATER_PUBKEY` (contributor
//! builds) or with `ARRUMO_STORE_BUILD` (stores update the app themselves) never check.
//!
//! A stable copy reads the update manifest of the latest release, as configured in
//! `tauri.conf.json`. A copy built with `ARRUMO_CHANNEL=beta` reads the beta channel's manifest
//! instead, which only ever lists beta versions, so it stays on betas.
//!
//! A launch marker guards against a release that breaks on start. It is written before anything
//! else runs and removed once the interface has stayed up for a while. When a launch finds it
//! left behind, Arrumo checks for a newer release before opening any data, and installs it
//! straight away, so a release that fails during startup can still be replaced.

use arrumo_workspaces::OrReport;
use std::{
    path::PathBuf,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, Runtime};
use tauri_plugin_updater::{Update, UpdaterExt};

const PUBKEY: Option<&str> = option_env!("ARRUMO_UPDATER_PUBKEY");
const STORE_BUILD: Option<&str> = option_env!("ARRUMO_STORE_BUILD");
/// The GitHub repository whose releases update this copy, as `owner/name`.
const REPOSITORY: Option<&str> = option_env!("ARRUMO_UPDATE_REPOSITORY");
const DEFAULT_REPOSITORY: &str = "aidevs-pt/arrumo-video-editor";
/// How long a check and download may hold up a launch after a failed one.
const RECOVERY_LIMIT: Duration = Duration::from_secs(90);
/// The delay before the routine check, so it never slows the first screen.
const FIRST_CHECK: Duration = Duration::from_secs(15);

/// The update the creator was offered, and its download once they chose to install on quit.
#[derive(Default)]
pub struct Updates {
    offered: Mutex<Option<Update>>,
    on_quit: Mutex<Option<(Update, Vec<u8>)>>,
    /// Set once the interface has rendered, so quitting counts as a normal launch.
    shown: AtomicBool,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AvailableUpdate {
    version: String,
    current_version: String,
    notes: Option<String>,
    /// Every version after the installed one up to this one, newest first, when the manifest
    /// lists them; `notes` is the fallback.
    history: Option<Vec<VersionNotes>>,
}

/// One entry of the manifest's `history`, which the release workflow writes from the changelog.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionNotes {
    version: String,
    #[serde(default)]
    date: Option<String>,
    #[serde(default)]
    preview: bool,
    notes: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStatus {
    /// Whether this build updates itself; store and contributor builds do not.
    enabled: bool,
    version: String,
    store: bool,
    /// `beta` for a copy that receives beta versions, otherwise `stable`.
    channel: &'static str,
}

/// The key that signs releases, and the Announcements list; `None` in contributor builds.
pub fn public_key() -> Option<&'static str> {
    PUBKEY.filter(|key| !key.trim().is_empty())
}

pub fn enabled() -> bool {
    PUBKEY.is_some_and(|key| !key.trim().is_empty()) && STORE_BUILD.is_none()
}

/// The updater plugin, for builds that update themselves.
pub fn plugin<R: Runtime>() -> Option<tauri::plugin::TauriPlugin<R, tauri_plugin_updater::Config>> {
    enabled().then(|| {
        tauri_plugin_updater::Builder::new()
            .pubkey(PUBKEY.unwrap_or_default())
            .build()
    })
}

fn marker(app: &AppHandle) -> Option<PathBuf> {
    Some(
        app.path()
            .app_local_data_dir()
            .ok()?
            .join("launch-in-progress"),
    )
}

/// Writes the launch marker and starts the update checks. Call first in setup: after a failed
/// launch this blocks while it looks for, and installs, a newer release.
pub fn start(app: &AppHandle) {
    if cfg!(windows)
        && let Some(folder) = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(PathBuf::from))
    {
        remove_moved_helpers(&folder);
    }
    let Some(marker) = marker(app) else {
        return;
    };
    let failed_before = marker.exists();
    let _ = std::fs::create_dir_all(marker.parent().unwrap_or(&marker));
    let _ = std::fs::write(&marker, b"");
    if !enabled() {
        return;
    }
    if failed_before {
        let installed = tauri::async_runtime::block_on(async {
            tokio::time::timeout(RECOVERY_LIMIT, async {
                let update = check(app).await.ok().flatten()?;
                update.download_and_install(|_, _| {}, || {}).await.ok()
            })
            .await
            .ok()
            .flatten()
            .is_some()
        });
        if installed {
            app.restart();
        }
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(FIRST_CHECK).await;
        if let Ok(Some(update)) = check(&app).await {
            let _ = app.emit("update-available", describe(&update));
            *app.state::<Updates>()
                .offered
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(update);
        }
    });
}

/// Deletes the helpers the Windows installer moved aside because they were still running during an
/// update (see `installer/hooks.nsh`). One still running stays until a later launch.
fn remove_moved_helpers(folder: &std::path::Path) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("arrumo-")
            && (name.ends_with(".exe.old") || name.ends_with(".exe.old2"))
        {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// The interface reports it rendered (`settled` false), then that it stayed up (`settled` true),
/// which ends the launch's guard.
#[tauri::command]
pub fn launch_ready(settled: bool, app: AppHandle, updates: tauri::State<'_, Updates>) {
    updates.shown.store(true, Ordering::Relaxed);
    if settled && let Some(marker) = marker(&app) {
        let _ = std::fs::remove_file(marker);
    }
}

/// Ends the launch's guard without the interface, for a launch that stops on purpose, such as one
/// that won't open data from a newer version: the next launch has no failed start to recover from.
pub fn launch_settled(app: &AppHandle) {
    if let Some(marker) = marker(app) {
        let _ = std::fs::remove_file(marker);
    }
}

/// Looks for a newer release and installs it, restarting into it. False when there is none or it
/// could not be installed.
pub async fn install_now(app: &AppHandle) -> bool {
    if !enabled() {
        return false;
    }
    let Ok(Some(update)) = check(app).await else {
        return false;
    };
    if update.download_and_install(|_, _| {}, || {}).await.is_err() {
        return false;
    }
    app.restart();
}

/// Clears the launch marker when the interface came up, and installs an update the creator chose to install on quit.
pub fn on_exit(app: &AppHandle) {
    let shown = app
        .try_state::<Updates>()
        .is_some_and(|updates| updates.shown.load(Ordering::Relaxed));
    if shown && let Some(marker) = marker(app) {
        let _ = std::fs::remove_file(marker);
    }
    let pending = app
        .try_state::<Updates>()
        .and_then(|updates| updates.on_quit.lock().ok()?.take());
    if let Some((update, bytes)) = pending {
        let _ = update.install(bytes);
    }
}

/// Where the beta channel's update manifest is published: a branch that holds only manifests,
/// replaced on each beta release. `latest.json` at the branch's top is what beta 0.2.0 read,
/// before the beta became a separate app; that copy cannot turn itself into the separate app, so
/// stable releases are offered to it there instead.
fn beta_manifest(repository: Option<&str>) -> String {
    let repository = repository
        .map(str::trim)
        .filter(|repository| !repository.is_empty())
        .unwrap_or(DEFAULT_REPOSITORY);
    format!("https://raw.githubusercontent.com/{repository}/channel-beta/app/latest.json")
}

/// Every check goes through here, so the routine check, the one asked for by hand and the
/// recovery after a failed launch all follow the copy's channel.
async fn check(app: &AppHandle) -> Result<Option<Update>, tauri_plugin_updater::Error> {
    let updater = if arrumo_workspaces::beta_channel() {
        app.updater_builder()
            .endpoints(vec![beta_manifest(REPOSITORY).parse()?])?
            .build()?
    } else {
        app.updater()?
    };
    match updater.check().await {
        // The server answered without a release, as before the first full release (previews
        // don't count): there's nothing newer. Network failures are other errors.
        Err(tauri_plugin_updater::Error::ReleaseNotFound) => Ok(None),
        result => result,
    }
}

fn describe(update: &Update) -> AvailableUpdate {
    AvailableUpdate {
        version: update.version.clone(),
        current_version: update.current_version.clone(),
        notes: update
            .body
            .as_deref()
            .map(|notes| notes.chars().take(4000).collect()),
        history: versions_between(&update.raw_json, &update.current_version, &update.version),
    }
}

/// The manifest's history entries newer than `current` and up to `target`, newest first. `None`
/// when the manifest has no usable history or none of it falls in between, so the dialog shows
/// `notes` instead. Previews appear here only under a later full release, since the updater
/// never offers a preview itself.
fn versions_between(
    manifest: &serde_json::Value,
    current: &str,
    target: &str,
) -> Option<Vec<VersionNotes>> {
    let current = semver::Version::parse(current).ok()?;
    let target = semver::Version::parse(target).ok()?;
    let entries = manifest.get("history")?.as_array()?;
    let mut between: Vec<(semver::Version, VersionNotes)> = entries
        .iter()
        .filter_map(|entry| serde_json::from_value::<VersionNotes>(entry.clone()).ok())
        .filter_map(|entry| Some((semver::Version::parse(&entry.version).ok()?, entry)))
        .filter(|(version, _)| *version > current && *version <= target)
        .collect();
    between.sort_by(|left, right| right.0.cmp(&left.0));
    between.dedup_by(|left, right| left.0 == right.0);
    (!between.is_empty()).then(|| between.into_iter().map(|(_, entry)| entry).collect())
}

#[tauri::command]
pub fn update_status(app: AppHandle) -> UpdateStatus {
    UpdateStatus {
        enabled: enabled(),
        version: app.package_info().version.to_string(),
        store: STORE_BUILD.is_some(),
        channel: if arrumo_workspaces::beta_channel() {
            "beta"
        } else {
            "stable"
        },
    }
}

/// Checks now, remembering the update so it can be installed.
#[tauri::command]
pub async fn check_for_update(app: AppHandle) -> Result<Option<AvailableUpdate>, &'static str> {
    if !enabled() {
        return Ok(None);
    }
    let update = check(&app).await.or_report("update_check_failed")?;
    let described = update.as_ref().map(describe);
    *app.state::<Updates>()
        .offered
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = update;
    Ok(described)
}

/// Downloads the offered update, then restarts into it (`now`) or installs it when Arrumo quits.
#[tauri::command]
pub async fn install_update(now: bool, app: AppHandle) -> Result<(), &'static str> {
    let update = app
        .state::<Updates>()
        .offered
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
        .ok_or("update_not_offered")?;
    let bytes = update
        .download(|_, _| {}, || {})
        .await
        .or_report("update_download_failed")?;
    if now {
        update.install(bytes).or_report("update_install_failed")?;
        app.restart();
    }
    *app.state::<Updates>()
        .on_quit
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some((update, bytes));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn manifest() -> serde_json::Value {
        json!({
            "version": "0.2.3",
            "notes": "The 0.2 previews, now stable.",
            "pub_date": "2026-12-22T10:00:00Z",
            "platforms": {
                "linux-x86_64": {"url": "https://example.com/arrumo.AppImage", "signature": "c2lnbmF0dXJl"}
            },
            "history": [
                {"version": "0.2.3", "date": "2026-12-22", "preview": false, "notes": "The 0.2 previews, now stable."},
                {"version": "0.2.1", "date": "2026-12-20", "preview": true, "notes": "### New\n\n- B"},
                {"version": "0.2.0", "date": "2026-12-18", "preview": true, "notes": "### New\n\n- A"},
                {"version": "0.1.24", "date": "2026-12-08", "preview": false, "notes": "### Fixes\n\n- C"},
                {"version": "0.1.23", "date": "2026-12-04", "preview": false, "notes": "### Fixes\n\n- D"}
            ]
        })
    }

    fn versions(history: Option<Vec<VersionNotes>>) -> Vec<String> {
        history
            .unwrap_or_default()
            .into_iter()
            .map(|entry| entry.version)
            .collect()
    }

    /// Copies installed today parse the manifest with the updater plugin this build locks. The
    /// extra `history` field must not stop them from finding the update.
    #[test]
    fn the_updater_reads_a_manifest_with_history() {
        let release: tauri_plugin_updater::RemoteRelease =
            serde_json::from_value(manifest()).unwrap();
        assert_eq!(release.version.to_string(), "0.2.3");
        assert_eq!(
            release.notes.as_deref(),
            Some("The 0.2 previews, now stable.")
        );
        assert!(release.download_url("linux-x86_64").is_ok());
    }

    #[test]
    fn the_dialog_lists_every_version_after_the_installed_one() {
        assert_eq!(
            versions(versions_between(&manifest(), "0.1.23", "0.2.3")),
            ["0.2.3", "0.2.1", "0.2.0", "0.1.24"]
        );
    }

    #[test]
    fn previews_appear_under_the_full_release_that_follows_them() {
        let history = versions_between(&manifest(), "0.1.24", "0.2.3").unwrap();
        assert_eq!(history.len(), 3);
        assert!(!history[0].preview);
        assert!(history[1].preview && history[2].preview);
    }

    #[test]
    fn a_version_missing_from_the_history_is_skipped() {
        let mut manifest = manifest();
        manifest["history"].as_array_mut().unwrap().remove(1);
        assert_eq!(
            versions(versions_between(&manifest, "0.1.24", "0.2.3")),
            ["0.2.3", "0.2.0"]
        );
    }

    #[test]
    fn without_a_usable_history_the_dialog_shows_the_notes() {
        assert_eq!(versions_between(&manifest(), "0.2.3", "0.2.3"), None);
        assert_eq!(
            versions_between(&json!({"version": "0.2.3"}), "0.1.23", "0.2.3"),
            None
        );
        assert_eq!(
            versions_between(&json!({"history": "none"}), "0.1.23", "0.2.3"),
            None
        );
        assert_eq!(
            versions_between(
                &json!({"history": [{"version": "soon", "notes": ""}]}),
                "0.1.23",
                "0.2.3"
            ),
            None
        );
    }

    #[test]
    fn the_beta_manifest_comes_from_the_repository_that_built_the_copy() {
        assert_eq!(
            beta_manifest(None),
            "https://raw.githubusercontent.com/aidevs-pt/arrumo-video-editor/channel-beta/app/latest.json"
        );
        assert_eq!(beta_manifest(Some(" ")), beta_manifest(None));
        let other = beta_manifest(Some("example/arrumo-copy"));
        assert_eq!(
            other,
            "https://raw.githubusercontent.com/example/arrumo-copy/channel-beta/app/latest.json"
        );
        assert!(other.parse::<tauri::Url>().is_ok());
    }

    #[test]
    fn moved_helpers_are_deleted_and_nothing_else() {
        let folder = std::env::temp_dir().join(format!("arrumo-moved-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let names = [
            "arrumo-workspaces.exe.old",
            "arrumo-ffmpeg.exe.old2",
            "arrumo-workspaces.exe",
            "arrumo-desktop.exe",
            "notes.old",
        ];
        for name in names {
            std::fs::write(folder.join(name), b"").unwrap();
        }
        remove_moved_helpers(&folder);
        let mut left: Vec<String> = std::fs::read_dir(&folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(
            left,
            ["arrumo-desktop.exe", "arrumo-workspaces.exe", "notes.old"]
        );
    }
}
