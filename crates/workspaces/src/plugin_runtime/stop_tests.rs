//! Stopping a call that is no longer wanted, and a job's claim while its call runs.
//!
//! Each test tells a stopped call from one that ran out of time by how the call ended, never
//! by a clock: the limits here are far longer than any of these calls should run.

use std::{
    io::Write,
    sync::atomic::AtomicUsize,
    thread,
    time::{Duration, Instant},
};

use serde_json::json;
use uuid::Uuid;

use super::{
    files_tests::{guest, megabyte, names, plugin_files, studio},
    *,
};
use crate::PluginActionJobRequest;

/// Far more time than a machine that stalls for a while takes from a call: one that is
/// stopped here was stopped for being unwanted.
fn limits() -> Limits {
    Limits {
        time: Duration::from_secs(300),
        ..Limits::declared(&PluginSandbox::default())
    }
}

fn run(input: &str, wanted: &mut dyn FnMut() -> bool) -> Result<Value, Stopped> {
    let home = tempfile::tempdir().unwrap();
    let granted = Granted {
        files: Some(megabyte(home.path())),
        ..Granted::default()
    };
    let input = serde_json::to_string(input).unwrap();
    execute_component(
        guest(false),
        &input,
        granted,
        &limits(),
        granted_imports,
        wanted,
    )
    .map(|answer| answer.value)
}

/// The three ways a call spends its time are stopped by three different means: a wait inside
/// the app by dropping the call, computing by the engine's deadline, and file calls by
/// whichever comes first.
#[test]
fn an_unwanted_call_is_stopped_whatever_it_is_doing() {
    for doing in ["sleep 60", "spin", "churn"] {
        // Counted and timed for the message alone: were this to fail, they tell a call that
        // was never asked about from one that did not see the answer.
        let (mut asked, started) = (0, Instant::now());
        let stopped = run(doing, &mut || {
            asked += 1;
            false
        })
        .unwrap_err();
        assert_eq!(
            stopped.outcome,
            CallOutcome::Unwanted,
            "{doing}: {stopped}, asked {asked} times in {:?}",
            started.elapsed()
        );
    }
}

#[test]
fn a_wanted_call_is_asked_about_and_goes_on() {
    let asked = AtomicUsize::new(0);
    let answer = run("sleep 3", &mut || {
        asked.fetch_add(1, Ordering::Relaxed);
        true
    });
    assert_eq!(answer.unwrap(), "slept");
    assert!(asked.load(Ordering::Relaxed) >= 1);
}

/// The test plugin with one action, `run`, for the whole app. `note` makes a package of its
/// own digest out of the same plugin.
fn package(id: &str, note: &str) -> Vec<u8> {
    let manifest = json!({
        "schemaVersion": 21, "id": id, "name": "Fixture", "description": note,
        "capabilities": {"actions": {"name": "Actions", "description": "Fixture"}},
        "code": {"backend": {"component": "backend.wasm", "sandbox": {
            "files": {}, "limits": {"scratchMiB": 1, "seconds": 60}
        }}},
        "actions": [{"id": "run", "label": "Run", "description": "Fixture", "scope": "app"}]
    });
    let mut package = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    package.start_file("manifest.json", options).unwrap();
    package.write_all(manifest.to_string().as_bytes()).unwrap();
    package.start_file("backend.wasm", options).unwrap();
    package.write_all(guest(false)).unwrap();
    package.finish().unwrap().into_inner()
}

const PLUGIN: &str = "fixture-jobs";

/// Installs the plugin and queues its action with `input`.
fn queued(store: &WorkspaceStore, input: &str) -> String {
    let plugin = store.install_plugin_zip_on(&package(PLUGIN, "Fixture"));
    let id = Uuid::new_v4().to_string();
    store
        .queue_plugin_action_job(&PluginActionJobRequest {
            id: id.clone(),
            workspace_id: None,
            plugin_id: PLUGIN.into(),
            action_id: "run".into(),
            package_sha256: plugin.package.unwrap().sha256,
            input: json!(input),
        })
        .unwrap();
    id
}

fn job(store: &WorkspaceStore, id: &str) -> Value {
    serde_json::to_value(store.plugin_action_job(None, id.parse().unwrap()).unwrap()).unwrap()
}

/// Waits for something another thread is about to do, which can include building the test
/// plugin on a machine that is doing a lot else. The limit is there to end a wait for
/// something that will never come.
fn until(what: &str, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(
            started.elapsed() < Duration::from_secs(600),
            "waited too long for {what}"
        );
        thread::sleep(Duration::from_millis(20));
    }
}

fn last_outcome(store: &WorkspaceStore) -> Value {
    let activity = serde_json::to_value(store.plugin_activity(Some(PLUGIN)).unwrap()).unwrap();
    activity[0]["outcome"].clone()
}

/// A job that runs longer than a claim lasts is still its first attempt's when it ends: no
/// other worker could claim it meanwhile.
#[test]
fn a_running_job_keeps_its_claim_longer_than_a_claim_lasts() {
    let (home, store) = studio();
    let database = home.path().join("arrumo.db");
    let id = queued(&store, "sleep 8");
    let ended = AtomicBool::new(false);
    let claimed_again = thread::scope(|scope| {
        let other = scope.spawn(|| {
            let other = WorkspaceStore::open(&database).unwrap();
            until("the job to run", || job(&other, &id)["state"] == "running");
            // As if most of the claim had passed already: five seconds of it are left.
            other
                .0
                .execute(
                    "UPDATE plugin_action_jobs SET lease_until = unixepoch() + 5",
                    [],
                )
                .unwrap();
            let mut claimed = 0;
            while !ended.load(Ordering::Relaxed) {
                if other.process_next_plugin_action_job().unwrap().is_some() {
                    claimed += 1;
                }
                thread::sleep(Duration::from_millis(100));
            }
            claimed
        });
        let done = store.process_next_plugin_action_job().unwrap().unwrap();
        ended.store(true, Ordering::Relaxed);
        assert_eq!(serde_json::to_value(done).unwrap()["state"], "completed");
        other.join().unwrap()
    });
    assert_eq!(claimed_again, 0);
    let job = job(&store, &id);
    assert_eq!(
        (&job["attempt"], &job["result"]),
        (&json!(1), &json!("slept"))
    );
}

/// A claim that passed was taken by another worker: the first run stops, and neither its
/// result nor anything else of it is written over the second attempt.
#[test]
fn a_job_claimed_again_stops_its_first_run() {
    let (home, store) = studio();
    let database = home.path().join("arrumo.db");
    let id = queued(&store, "sleep 60");
    thread::scope(|scope| {
        scope.spawn(|| {
            let other = WorkspaceStore::open(&database).unwrap();
            until("the job to run", || job(&other, &id)["state"] == "running");
            // What a second worker's claim does once the first claim has passed.
            other
                .0
                .execute(
                    "UPDATE plugin_action_jobs
                     SET attempt = attempt + 1, lease_until = unixepoch() + 120",
                    [],
                )
                .unwrap();
        });
        store.process_next_plugin_action_job().unwrap();
    });
    assert_eq!(last_outcome(&store), "stopped");
    let job = job(&store, &id);
    assert_eq!(
        (&job["state"], &job["attempt"], &job["result"]),
        (&json!("running"), &json!(2), &Value::Null)
    );
}

/// A call that is running when its plugin is removed is stopped, and the plugin's folder is
/// gone once it has: the removal itself can only take what the call has written by then.
#[test]
fn a_call_stops_when_its_plugin_is_removed_and_leaves_no_folder() {
    let (home, store) = studio();
    let database = home.path().join("arrumo.db");
    store.install_plugin_zip_on(&package(PLUGIN, "Fixture"));
    let folder = plugin_files(home.path(), PLUGIN);
    thread::scope(|scope| {
        scope.spawn(|| {
            let other = WorkspaceStore::open(&database).unwrap();
            until("the call to write", || folder.join("app/litter-3").exists());
            assert!(other.remove_installed_plugin_manifest(PLUGIN).unwrap());
        });
        let stopped = store.invoke_plugin_action(PLUGIN, "run", None, &json!("litter"));
        stopped.unwrap_err();
    });
    assert_eq!(last_outcome(&store), "stopped");
    assert!(!folder.exists(), "{:?}", names(&folder));
}

/// A removal that could not take the folder, as on Windows while a call has it open: the
/// folder goes once the call has ended.
#[test]
fn a_folder_its_removal_could_not_take_goes_when_the_call_has_ended() {
    let (home, store) = studio();
    let database = home.path().join("arrumo.db");
    store.install_plugin_zip_on(&package(PLUGIN, "Fixture"));
    let folder = plugin_files(home.path(), PLUGIN);
    thread::scope(|scope| {
        scope.spawn(|| {
            let other = WorkspaceStore::open(&database).unwrap();
            until("the call to write", || folder.join("app/litter-3").exists());
            // What a removal does first, without the folder that it then failed to remove.
            other
                .0
                .execute("DELETE FROM installed_plugin_manifests", [])
                .unwrap();
        });
        let stopped = store.invoke_plugin_action(PLUGIN, "run", None, &json!("litter"));
        stopped.unwrap_err();
    });
    // Its folder was still there and its plugin still on: it stopped for its package alone.
    assert_eq!(last_outcome(&store), "stopped");
    assert!(!folder.exists(), "{:?}", names(&folder));
}

/// A call stays wanted exactly while the catalog says its plugin is on, for the plugins that
/// come with the app as for an imported one: otherwise every long call of theirs would stop.
#[test]
fn a_call_is_wanted_while_the_catalog_says_its_plugin_is_on() {
    let (_home, store) = studio();
    store.install_plugin_zip_on(&package(PLUGIN, "Fixture"));
    let agree = |store: &WorkspaceStore| {
        let mut with_code = 0;
        for plugin in store.plugin_catalog().unwrap() {
            let Some(package) = &plugin.package else {
                continue;
            };
            let id = &plugin.manifest.id;
            let runs = store.plugin_package_runs(id, &package.sha256).unwrap();
            assert_eq!(runs, plugin.active, "{id}");
            assert!(!store.plugin_package_runs(id, &"0".repeat(64)).unwrap());
            with_code += 1;
        }
        with_code
    };
    assert!(agree(&store) >= 1);
    for plugin in store.plugin_catalog().unwrap() {
        let _ = store.set_plugin_active(&plugin.manifest.id, !plugin.active);
    }
    agree(&store);
}

/// Turned off while its call runs, a plugin stops and keeps its files.
#[test]
fn a_call_stops_when_its_plugin_is_turned_off() {
    let (home, store) = studio();
    let database = home.path().join("arrumo.db");
    store.install_plugin_zip_on(&package(PLUGIN, "Fixture"));
    let folder = plugin_files(home.path(), PLUGIN).join("app");
    thread::scope(|scope| {
        scope.spawn(|| {
            let other = WorkspaceStore::open(&database).unwrap();
            until("the call to write", || folder.join("litter-3").exists());
            other.set_plugin_active(PLUGIN, false).unwrap();
        });
        let stopped = store.invoke_plugin_action(PLUGIN, "run", None, &json!("litter"));
        stopped.unwrap_err();
    });
    assert_eq!(last_outcome(&store), "stopped");
    assert!(folder.join("litter-3").exists());
}

/// What a call wrote after its plugin was removed or replaced, as a call does that was
/// already running: gone once the call has ended, and never the files of the package that is
/// installed.
#[test]
fn what_a_call_left_after_its_package_was_taken_away_is_removed() {
    let (home, store) = studio();
    let digest = |note: &str| {
        let plugin = store.install_plugin_zip_on(&package(PLUGIN, note));
        plugin.package.unwrap().sha256
    };
    let folder = megabyte(&plugin_files(home.path(), PLUGIN).join("app"));
    let leave = || {
        std::fs::create_dir_all(&folder.folder).unwrap();
        std::fs::write(folder.folder.join("left.txt"), "left").unwrap();
    };
    let forget = |package: &str| {
        store.forget_what_an_outlived_package_left(PLUGIN, package, Some(&folder));
    };
    let first = digest("Fixture");
    leave();
    forget(&first);
    assert_eq!(names(&folder.folder), ["left.txt"]);

    assert!(store.remove_installed_plugin_manifest(PLUGIN).unwrap());
    leave();
    forget(&first);
    assert!(!plugin_files(home.path(), PLUGIN).exists());

    let second = digest("Another package");
    leave();
    forget(&first);
    assert_eq!(names(&folder.folder), [""; 0]);
    leave();
    forget(&second);
    assert_eq!(names(&folder.folder), ["left.txt"]);
}

/// Another package installed under the same ID while a call runs: the call stops, and what it
/// wrote after the new package came does not stay in the new package's folder.
#[test]
fn a_call_stops_when_its_plugin_is_replaced_and_leaves_the_new_one_an_empty_folder() {
    let (home, store) = studio();
    let database = home.path().join("arrumo.db");
    store.install_plugin_zip_on(&package(PLUGIN, "Fixture"));
    let folder = plugin_files(home.path(), PLUGIN).join("app");
    thread::scope(|scope| {
        scope.spawn(|| {
            let other = WorkspaceStore::open(&database).unwrap();
            until("the call to write", || folder.join("litter-3").exists());
            assert!(other.remove_installed_plugin_manifest(PLUGIN).unwrap());
            // Windows keeps a file that is open. Until the stopped call lets go, the folder of
            // the package that went cannot be removed there, and an install that would leave
            // it to the new package is refused (#384).
            let another = package(PLUGIN, "Another package");
            until("the new package to be taken", || {
                let refused = match other.install_plugin_zip(another.as_slice()) {
                    Ok(_) => return true,
                    Err(refused) => refused.to_string(),
                };
                assert_eq!(refused, "Could not remove the plugin's files");
                false
            });
            other.set_plugin_active(PLUGIN, true).unwrap();
        });
        let stopped = store.invoke_plugin_action(PLUGIN, "run", None, &json!("litter"));
        stopped.unwrap_err();
    });
    assert_eq!(last_outcome(&store), "stopped");
    assert!(!folder.exists() || names(&folder).is_empty());
    // The new package runs, in a folder of its own making.
    let answer = store.invoke_plugin_action(PLUGIN, "run", None, &json!("write note.txt hello"));
    assert_eq!(answer.unwrap(), "ok ()");
}
