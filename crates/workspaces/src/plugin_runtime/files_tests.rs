//! A plugin's folder, tested with a backend as an author writes one: ordinary Rust file calls
//! built for WASI 0.2 (`tests/fixtures/files-guest`), so what is tested is what authors ship.

use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
};

use serde_json::json;

use super::*;

/// The test plugin, built once for each test run. `net` builds the one that also imports
/// sockets.
pub(super) fn guest(net: bool) -> &'static [u8] {
    static PLAIN: OnceLock<Vec<u8>> = OnceLock::new();
    static NET: OnceLock<Vec<u8>> = OnceLock::new();
    let built = if net { &NET } else { &PLAIN };
    built.get_or_init(|| {
        let editor = Path::new(env!("CARGO_MANIFEST_DIR"));
        // A folder of its own for each of the two, which are one file name.
        let name = if net { "net" } else { "plain" };
        let target = editor.join("../../target/files-guest").join(name);
        let mut cargo = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
        cargo
            .args([
                "build",
                "--release",
                "--locked",
                "--target",
                "wasm32-wasip2",
            ])
            .arg("--manifest-path")
            .arg(editor.join("tests/fixtures/files-guest/Cargo.toml"))
            .arg("--target-dir")
            .arg(&target);
        if net {
            cargo.args(["--features", "net"]);
        }
        // What this test run was built with says nothing about how a plugin is built.
        for inherited in [
            "RUSTFLAGS",
            "CARGO_ENCODED_RUSTFLAGS",
            "CARGO_TARGET_DIR",
            "CARGO_BUILD_TARGET",
            "RUSTC_WRAPPER",
            "RUSTC_WORKSPACE_WRAPPER",
        ] {
            cargo.env_remove(inherited);
        }
        let built = cargo.output().expect("cargo builds the test plugin");
        assert!(
            built.status.success(),
            "The test plugin did not build. It needs the wasm32-wasip2 target, which \
             rust-toolchain.toml installs:\n{}",
            String::from_utf8_lossy(&built.stderr)
        );
        fs::read(target.join("wasm32-wasip2/release/files_guest.wasm")).unwrap()
    })
}

fn package(id: &str, schema: u32, sandbox: Value) -> Vec<u8> {
    let manifest = json!({
        "schemaVersion": schema, "id": id, "name": "Fixture", "description": "Fixture",
        "capabilities": {"keep": {"name": "Keep", "description": "Fixture"}},
        "code": {"backend": {"component": "backend.wasm", "sandbox": sandbox}}
    });
    let mut package = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    package.start_file("manifest.json", options).unwrap();
    package.write_all(manifest.to_string().as_bytes()).unwrap();
    package.start_file("backend.wasm", options).unwrap();
    package.write_all(guest(false)).unwrap();
    package.finish().unwrap().into_inner()
}

/// A database that is a file, as the app's is, with the folder that holds it.
pub(super) fn studio() -> (tempfile::TempDir, WorkspaceStore) {
    let home = tempfile::tempdir().unwrap();
    let store = WorkspaceStore::open(home.path().join("arrumo.db")).unwrap();
    (home, store)
}

pub(super) fn plugin_files(home: &Path, id: &str) -> PathBuf {
    home.join("arrumo.db.plugin-files")
        .join(format!("plugin-{id}"))
}

/// A folder for a megabyte, wherever the disk stands.
pub(super) fn megabyte(folder: &Path) -> Scratch {
    fs::create_dir_all(folder).unwrap();
    Scratch {
        folder: folder.to_path_buf(),
        max_bytes: 1 << 20,
        free_floor: 0,
    }
}

fn run(files: Scratch, input: &str, limit: Duration) -> Result<String, Stopped> {
    let granted = Granted {
        files: Some(files),
        ..Granted::default()
    };
    let limits = Limits {
        time: limit,
        ..Limits::declared(&PluginSandbox::default())
    };
    let input = serde_json::to_string(input).unwrap();
    execute_component(
        guest(false),
        &input,
        granted,
        &limits,
        granted_imports,
        &mut || true,
    )
    .map(|answer| answer.value.as_str().unwrap().to_owned())
}

pub(super) const A_WHILE: Duration = Duration::from_secs(30);

pub(super) fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn a_backend_keeps_files_between_calls_in_a_folder_for_each_workspace() {
    let (home, store) = studio();
    let workspace = store.create("First").unwrap().id;
    store.install_plugin_zip_on(&package("fixture-files", 21, json!({"files": {}})));
    let call = |input: &str| store.invoke_plugin_component("fixture-files", &json!(input));
    assert_eq!(call("write note.txt hello").unwrap(), "ok ()");
    assert_eq!(call("read note.txt").unwrap(), r#"ok "hello""#);
    assert_eq!(call("folder deep/down").unwrap(), "ok ()");
    assert_eq!(call("write deep/down/more.txt more").unwrap(), "ok ()");
    // It is given its folder and nothing else.
    assert_eq!(call("given").unwrap(), "0 variables, 0 arguments");

    // The workspace has a folder of its own.
    let within = store
        .invoke_plugin_in_workspace("fixture-files", workspace, &json!("read note.txt"))
        .unwrap();
    assert_eq!(within, "refused NotFound");
    let folders = plugin_files(home.path(), "fixture-files");
    assert_eq!(names(&folders), ["app", &format!("workspace-{workspace}")]);
    assert_eq!(
        fs::read_to_string(folders.join("app/note.txt")).unwrap(),
        "hello"
    );
}

#[test]
fn nothing_leads_out_of_the_folder() {
    let home = tempfile::tempdir().unwrap();
    let folder = home.path().join("folder");
    let outside = home.path().join("outside.txt");
    fs::create_dir_all(home.path().join("outside-folder")).unwrap();
    fs::create_dir_all(&folder).unwrap();
    fs::write(&outside, "secret").unwrap();
    fs::write(home.path().join("outside-folder/inner.txt"), "secret").unwrap();
    fs::write(folder.join("note.txt"), "mine").unwrap();
    // Links that are already there, as another program could leave them. A system that cannot
    // make them fails this test: skipping it would leave the links untested there.
    const NEEDED: &str =
        "this test makes links: on Windows it needs Developer Mode or an administrator";
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        symlink(&outside, folder.join("to-a-path")).expect(NEEDED);
        symlink("../outside.txt", folder.join("to-the-parent")).expect(NEEDED);
        symlink("../outside-folder", folder.join("to-a-folder")).expect(NEEDED);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::{symlink_dir, symlink_file};
        symlink_file(&outside, folder.join("to-a-path")).expect(NEEDED);
        symlink_file("..\\outside.txt", folder.join("to-the-parent")).expect(NEEDED);
        symlink_dir("..\\outside-folder", folder.join("to-a-folder")).expect(NEEDED);
    }
    let outside = outside.display().to_string();
    let ask = |input: &str| run(megabyte(&folder), input, A_WHILE).unwrap();
    for attempt in [
        "read ../outside.txt".to_owned(),
        "read deep/../../outside.txt".to_owned(),
        format!("read {outside}"),
        "read /etc/hostname".to_owned(),
        "read to-a-path".to_owned(),
        "read to-the-parent".to_owned(),
        "read to-a-folder/inner.txt".to_owned(),
        "list to-a-folder".to_owned(),
        "list ..".to_owned(),
        "hard-link ../outside.txt mine-hard".to_owned(),
        format!("hard-link {outside} mine-hard"),
        "rename note.txt ../moved.txt".to_owned(),
        "rename ../outside.txt taken.txt".to_owned(),
        "write ../made.txt made".to_owned(),
        "write to-the-parent changed".to_owned(),
        "folder ../made-folder".to_owned(),
    ] {
        let answer = ask(&attempt);
        assert!(answer.starts_with("refused"), "{attempt}: {answer}");
    }
    // A link the backend makes is made or not, and never followed out.
    for attempt in [
        "link ../outside.txt mine-out".to_owned(),
        format!("link {outside} mine-path"),
        "link ../outside-folder/inner.txt mine-inner".to_owned(),
    ] {
        let answer = ask(&attempt);
        let (_, read) = answer.split_once(" then ").unwrap();
        assert!(read.starts_with("refused"), "{attempt}: {answer}");
    }
    // One that stays inside works.
    assert_eq!(ask("link note.txt mine-in"), r#"ok () then ok "mine""#);

    assert_eq!(
        fs::read_to_string(home.path().join("outside.txt")).unwrap(),
        "secret"
    );
    assert_eq!(
        names(home.path()),
        ["folder", "outside-folder", "outside.txt"]
    );
    assert_eq!(names(&home.path().join("outside-folder")), ["inner.txt"]);
}

#[test]
fn a_backend_that_sleeps_is_dropped_at_its_time() {
    let home = tempfile::tempdir().unwrap();
    // Built before the clock starts: the first test to ask for it waits for its build.
    guest(false);
    let started = Instant::now();
    let stopped = run(megabyte(home.path()), "sleep 60", Duration::from_secs(1)).unwrap_err();
    assert_eq!(stopped.outcome, CallOutcome::OutOfTime);
    assert!(started.elapsed() < A_WHILE, "after {:?}", started.elapsed());
}

#[test]
fn a_call_that_overfills_its_folder_is_stopped_and_the_folder_emptied() {
    let home = tempfile::tempdir().unwrap();
    let ask = |input: &str| run(megabyte(home.path()), input, A_WHILE);
    let kept = |ask: &dyn Fn(&str) -> Result<String, Stopped>| {
        assert_eq!(ask("folder deep").unwrap(), "ok ()");
        assert_eq!(ask("write deep/kept.txt kept").unwrap(), "ok ()");
    };
    // While it runs: found at a look at the folder, long before the call would end.
    kept(&ask);
    let started = Instant::now();
    let stopped = ask("fill-and-stay 3").unwrap_err();
    assert_eq!(stopped.outcome, CallOutcome::OutOfDisk);
    assert!(started.elapsed() < A_WHILE, "after {:?}", started.elapsed());
    assert_eq!(
        names(home.path()),
        [""; 0],
        "all of it goes, and the folder stays"
    );

    // As it answers: the answer does not count.
    kept(&ask);
    assert_eq!(ask("fill 3").unwrap_err().outcome, CallOutcome::OutOfDisk);
    assert_eq!(names(home.path()), [""; 0]);

    // By the number of files, however small.
    kept(&ask);
    assert_eq!(
        ask("many 5000").unwrap_err().outcome,
        CallOutcome::OutOfDisk
    );
    assert_eq!(names(home.path()), [""; 0]);

    // The next call works again, and a megabyte is allowed.
    assert_eq!(ask("fill 1").unwrap(), "ok ()");
    assert_eq!(
        ask("write note.txt hello").unwrap_err().outcome,
        CallOutcome::OutOfDisk
    );
    assert_eq!(ask("write note.txt hello").unwrap(), "ok ()");
}

#[test]
fn a_folder_found_over_its_size_is_emptied_before_the_call() {
    let home = tempfile::tempdir().unwrap();
    fs::write(home.path().join("left.bin"), vec![0; (1 << 20) + 1]).unwrap();
    let answer = run(megabyte(home.path()), "list .", A_WHILE).unwrap();
    assert_eq!(answer, "ok 0");
}

#[test]
fn a_nearly_full_disk_stops_a_call_and_empties_nothing() {
    let home = tempfile::tempdir().unwrap();
    assert_eq!(
        run(megabyte(home.path()), "write note.txt hello", A_WHILE).unwrap(),
        "ok ()"
    );
    let nearly_full = Scratch {
        free_floor: u64::MAX,
        ..megabyte(home.path())
    };
    let stopped = run(nearly_full, "write other.txt more", A_WHILE).unwrap_err();
    assert_eq!(stopped.outcome, CallOutcome::OutOfDisk);
    assert!(!stopped.overfilled);
    assert_eq!(names(home.path()), ["note.txt"]);
}

/// A backend can count on 16 files in use at once, each written and read while all are open.
/// What it cannot do is take the app's own open files.
#[test]
fn a_call_holds_only_so_many_files_open() {
    let home = tempfile::tempdir().unwrap();
    let ask = |input: &str| run(megabyte(home.path()), input, A_WHILE);
    assert_eq!(ask("use 16").unwrap(), "held 16, used 16");
    let stopped = ask("open 500").unwrap_err();
    assert_eq!(stopped.outcome, CallOutcome::Failed);
    assert!(names(home.path()).len() <= MAX_OPEN + 16);
    assert_eq!(ask("use 16").unwrap(), "held 16, used 16");
}

/// Folders nested deeper than a path can name, or than a process has open files for, cannot be
/// measured or removed by their paths. Left alone they would fail every later call.
#[test]
fn a_folder_nested_too_deep_to_measure_is_emptied_like_one_over_its_size() {
    let home = tempfile::tempdir().unwrap();
    // The app's folders sit under a path of their own, which counts toward the longest path
    // the system reads (4,096 bytes on Linux, 1,024 on macOS). A backend names its folders
    // from its own folder, so it can nest them until the app can no longer name them.
    let (folder, depth) = if cfg!(target_os = "linux") {
        (
            home.path()
                .join("a".repeat(200))
                .join("b".repeat(200))
                .join("c".repeat(200)),
            1900,
        )
    } else if cfg!(unix) {
        (
            home.path()
                .join("a".repeat(200))
                .join("b".repeat(200))
                .join("c".repeat(200)),
            450,
        )
    } else {
        (home.path().to_path_buf(), 450)
    };
    let ask = |input: &str| run(megabyte(&folder), input, A_WHILE);
    assert_eq!(ask("write kept.txt kept").unwrap(), "ok ()");
    let nested = ask(&format!("folder {}", "d/".repeat(depth)));
    // Where a path has a longest length, the folder cannot be measured as the call answers.
    #[cfg(unix)]
    assert_eq!(
        nested.as_ref().unwrap_err().outcome,
        CallOutcome::OutOfDisk,
        "{nested:?}"
    );
    // Elsewhere it can, and the call that overfills it is the one that has it emptied.
    if nested.is_ok() {
        assert_eq!(ask("fill 3").unwrap_err().outcome, CallOutcome::OutOfDisk);
    }
    assert_eq!(names(&folder), [""; 0]);
    assert_eq!(ask("write kept.txt kept").unwrap(), "ok ()");
}

#[test]
fn what_a_backend_prints_goes_nowhere() {
    let home = tempfile::tempdir().unwrap();
    assert_eq!(
        run(megabyte(home.path()), "say hello", A_WHILE).unwrap(),
        "said"
    );
}

/// Two calls of a plugin share its folder, and neither can tell who filled it: the one that
/// looks first is stopped and empties it, and the other goes on in an empty folder.
#[test]
fn two_calls_in_one_folder_lose_it_together() {
    let home = tempfile::tempdir().unwrap();
    let ask = |input: &'static str| run(megabyte(home.path()), input, A_WHILE);
    assert_eq!(ask("write note.txt hello").unwrap(), "ok ()");
    let (staying, filling) = thread::scope(|scope| {
        let staying = scope.spawn(|| ask("sleep 6"));
        thread::sleep(Duration::from_secs(1));
        let filling = ask("fill 3");
        (staying.join().unwrap(), filling)
    });
    let ended = [staying, filling].map(|ended| ended.map_err(|stopped| stopped.outcome));
    assert!(ended.contains(&Err(CallOutcome::OutOfDisk)), "{ended:?}");
    for ended in &ended {
        assert!(
            matches!(ended, Ok(_) | Err(CallOutcome::OutOfDisk)),
            "{ended:?}"
        );
    }
    assert_eq!(names(home.path()), [""; 0]);
    assert_eq!(ask("write note.txt hello").unwrap(), "ok ()");
}

#[test]
fn a_backend_gets_files_only_if_it_declared_them_and_never_sockets() {
    let limits = Limits::declared(&PluginSandbox::default());
    let undeclared = execute_component(
        guest(false),
        "\"given\"",
        Granted::default(),
        &limits,
        granted_imports,
        &mut || true,
    )
    .unwrap_err();
    assert!(
        undeclared.to_string().contains("could not start"),
        "{undeclared}"
    );

    let home = tempfile::tempdir().unwrap();
    let granted = Granted {
        files: Some(megabyte(home.path())),
        ..Granted::default()
    };
    let sockets = execute_component(
        guest(true),
        "\"given\"",
        granted,
        &limits,
        granted_imports,
        &mut || true,
    )
    .unwrap_err();
    assert!(sockets.to_string().contains("wasi:sockets/"), "{sockets}");
}

#[test]
fn a_removed_plugin_leaves_no_files_for_the_next_one_with_its_id() {
    let (home, store) = studio();
    let files = json!({"files": {}, "limits": {"scratchMiB": 1}});
    let install = || store.install_plugin_zip_on(&package("fixture-files", 21, files.clone()));
    let call = |input: &str| store.invoke_plugin_component("fixture-files", &json!(input));
    install();
    assert_eq!(call("write note.txt hello").unwrap(), "ok ()");
    // What it declared is what it gets: a megabyte, and the record says how the call ended.
    call("fill 3").unwrap_err();
    let activity = serde_json::to_value(store.plugin_activity(Some("fixture-files")).unwrap());
    assert_eq!(activity.unwrap()[0]["outcome"], "out_of_disk");
    assert_eq!(call("write note.txt hello").unwrap(), "ok ()");

    // Turned off, it keeps its files.
    store.set_plugin_active("fixture-files", false).unwrap();
    store.set_plugin_active("fixture-files", true).unwrap();
    assert_eq!(call("read note.txt").unwrap(), r#"ok "hello""#);

    assert!(
        store
            .remove_installed_plugin_manifest("fixture-files")
            .unwrap()
    );
    let folders = plugin_files(home.path(), "fixture-files");
    assert!(!folders.exists());

    // Files that a failed removal left are gone before the next package runs.
    fs::create_dir_all(folders.join("app")).unwrap();
    fs::write(folders.join("app/note.txt"), "left behind").unwrap();
    install();
    assert_eq!(call("read note.txt").unwrap(), "refused NotFound");
}

#[test]
fn files_need_schema_twenty_one_and_a_size_within_the_maximum() {
    let (_home, store) = studio();
    let installs = |schema: u32, sandbox: Value| {
        let installed =
            store.install_plugin_zip(package("fixture-files", schema, sandbox).as_slice());
        let installed = installed.is_ok();
        if installed {
            assert!(
                store
                    .remove_installed_plugin_manifest("fixture-files")
                    .unwrap()
            );
        }
        installed
    };
    assert!(installs(21, json!({"files": {}})));
    assert!(installs(
        21,
        json!({"files": {}, "limits": {"scratchMiB": 1}})
    ));
    assert!(installs(
        21,
        json!({"files": {}, "store": {}, "limits": {"scratchMiB": 1024, "seconds": 60}})
    ));
    assert!(installs(21, json!({"store": {}})));

    assert!(!installs(20, json!({"files": {}})));
    assert!(!installs(20, json!({"limits": {"scratchMiB": 8}})));
    // A size for a folder it did not ask for.
    assert!(!installs(21, json!({"limits": {"scratchMiB": 8}})));
    assert!(!installs(
        21,
        json!({"files": {}, "limits": {"scratchMiB": 0}})
    ));
    assert!(!installs(
        21,
        json!({"files": {}, "limits": {"scratchMiB": 1025}})
    ));
    assert!(!installs(21, json!({"files": {"folder": "elsewhere"}})));
    assert!(!installs(21, json!({"files": null})));
}
