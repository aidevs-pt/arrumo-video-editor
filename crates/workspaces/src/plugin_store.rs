use std::{
    collections::{BTreeMap, BTreeSet},
    io,
};

use rusqlite::{TransactionBehavior, params};
use wasmtime::component::{ComponentType, Lower};

use crate::{WorkspaceStore, because, plugin_action_jobs::Claim};

const MAX_KEY_BYTES: usize = 128;
const MAX_VALUE_BYTES: usize = 64 * 1024;
const MAX_KEYS: usize = 256;
/// Keys and values together.
const MAX_STORE_BYTES: usize = 1024 * 1024;

/// Why a value was not kept, as `store-error` of the plugin interface.
#[derive(Clone, Copy, ComponentType, Debug, Eq, Lower, PartialEq)]
#[component(enum)]
#[repr(u8)]
pub(crate) enum StoreError {
    #[component(name = "key-invalid")]
    KeyInvalid,
    #[component(name = "value-too-large")]
    ValueTooLarge,
    #[component(name = "full")]
    Full,
}

/// A plugin's store as one call sees it: what it held when the call began, with the call's own
/// changes on top. Nothing reaches the database until the call has answered.
#[derive(Debug, Default)]
pub(crate) struct StoreView {
    entries: BTreeMap<String, Vec<u8>>,
    changed: BTreeSet<String>,
}

impl StoreView {
    pub fn get(&self, key: &str) -> Option<Vec<u8>> {
        self.entries.get(key).cloned()
    }

    pub fn set(&mut self, key: String, value: Vec<u8>) -> Result<(), StoreError> {
        if !valid_key(&key) {
            return Err(StoreError::KeyInvalid);
        }
        if value.len() > MAX_VALUE_BYTES {
            return Err(StoreError::ValueTooLarge);
        }
        let replaced = self.entries.get(&key).map(|old| key.len() + old.len());
        let bytes = self.bytes() - replaced.unwrap_or(0) + key.len() + value.len();
        let keys = self.entries.len() + usize::from(replaced.is_none());
        if keys > MAX_KEYS || bytes > MAX_STORE_BYTES {
            return Err(StoreError::Full);
        }
        self.changed.insert(key.clone());
        self.entries.insert(key, value);
        Ok(())
    }

    pub fn delete(&mut self, key: &str) {
        if self.entries.remove(key).is_some() {
            self.changed.insert(key.to_owned());
        }
    }

    pub fn keys(&self, prefix: &str) -> Vec<String> {
        self.entries
            .keys()
            .filter(|key| key.starts_with(prefix))
            .cloned()
            .collect()
    }

    fn bytes(&self) -> usize {
        self.entries
            .iter()
            .map(|(key, value)| key.len() + value.len())
            .sum()
    }
}

/// Visible ASCII, so a key reads the same in every language and tool.
fn valid_key(key: &str) -> bool {
    (1..=MAX_KEY_BYTES).contains(&key.len()) && key.bytes().all(|byte| byte.is_ascii_graphic())
}

impl WorkspaceStore {
    /// What a plugin's store holds for a workspace, or for the whole app.
    pub(crate) fn plugin_store_view(
        &self,
        plugin_id: &str,
        workspace_id: Option<i64>,
    ) -> io::Result<StoreView> {
        let unavailable = || because("Could not read the plugin's store");
        let mut query = self
            .0
            .prepare(
                "SELECT key, value FROM plugin_store
                 WHERE plugin_id = ?1 AND workspace_id IS ?2",
            )
            .map_err(unavailable())?;
        let entries = query
            .query_map(params![plugin_id, workspace_id], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .map_err(unavailable())?
            .collect::<rusqlite::Result<_>>()
            .map_err(unavailable())?;
        Ok(StoreView {
            entries,
            changed: BTreeSet::new(),
        })
    }

    /// Writes what a call that answered changed, all of it or none. No lock was held while the
    /// call ran, so two things are checked again here, under the write lock:
    ///
    /// - the package the call ran is still installed. A plugin removed meanwhile had its store
    ///   deleted, and writing now would leave data for the next package with its id;
    /// - the store's size, since another call may have written. A call that would take it over
    ///   its limits fails whole.
    pub(crate) fn keep_plugin_store(
        &self,
        plugin_id: &str,
        package_sha256: &str,
        workspace_id: Option<i64>,
        view: &StoreView,
        claim: Option<Claim<'_>>,
    ) -> io::Result<()> {
        if view.changed.is_empty() {
            return Ok(());
        }
        let failed = || because("Could not write the plugin's store");
        let tx = rusqlite::Transaction::new_unchecked(&self.0, TransactionBehavior::Immediate)
            .map_err(failed())?;
        self.resolve_plugin_package(plugin_id, Some(package_sha256))
            .map_err(because("The plugin was removed or changed while it ran"))?;
        // A job that was claimed again runs a second time, and that run's writes are the ones
        // kept. Checked here, under the write lock, so no claim can come in between.
        if let Some(claim) = claim
            && !claim.holds(&tx)?
        {
            return Err(io::Error::other(
                "The job was claimed again while the plugin ran",
            ));
        }
        for key in &view.changed {
            tx.execute(
                "DELETE FROM plugin_store
                 WHERE plugin_id = ?1 AND workspace_id IS ?2 AND key = ?3",
                params![plugin_id, workspace_id, key],
            )
            .map_err(failed())?;
            if let Some(value) = view.entries.get(key) {
                tx.execute(
                    "INSERT INTO plugin_store (plugin_id, workspace_id, key, value)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![plugin_id, workspace_id, key, value],
                )
                .map_err(failed())?;
            }
        }
        let (keys, bytes): (i64, i64) = tx
            .query_row(
                "SELECT count(*), ifnull(sum(length(CAST(key AS BLOB)) + length(value)), 0)
                 FROM plugin_store WHERE plugin_id = ?1 AND workspace_id IS ?2",
                params![plugin_id, workspace_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(failed())?;
        if keys > MAX_KEYS as i64 || bytes > MAX_STORE_BYTES as i64 {
            return Err(io::Error::other(
                "The plugin's store is full: another call filled it meanwhile",
            ));
        }
        tx.commit().map_err(failed())
    }

    /// A removed plugin's data goes with it, so a package that takes its id later starts empty.
    pub(crate) fn forget_plugin_store(&self, plugin_id: &str) -> rusqlite::Result<()> {
        self.0
            .execute("DELETE FROM plugin_store WHERE plugin_id = ?1", [plugin_id])
            .map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Write};

    use serde_json::{Value, json};

    use super::*;

    /// The store as the Plugin SDK publishes it in `wit/plugin.wit`. A guest built from this
    /// text has to link, so the app's side and the published interface cannot drift apart
    /// unseen.
    const INTERFACE: &str = r#"
        package arrumo:plugin@0.2.0;

        interface store {
            enum store-error { key-invalid, value-too-large, full }
            get: func(key: string) -> option<list<u8>>;
            set: func(key: string, value: list<u8>) -> result<_, store-error>;
            delete: func(key: string);
            keys: func(prefix: string) -> list<string>;
        }

        world sandboxed-plugin {
            import store;
            import read-workspace-context: func() -> string;
            export invoke: func(input: string) -> string;
        }
    "#;

    /// A guest that uses its whole input as a key: it reads the key, keeps the input under it,
    /// and answers `[had, error]`: whether the key held a value before, and 0 or 1 plus the
    /// case of the error `set` gave. The input `7` traps after the `set`.
    const GUEST: &str = r#"
      (module
        (import "arrumo:plugin/store@0.2.0" "get" (func $get (param i32 i32 i32)))
        (import "arrumo:plugin/store@0.2.0" "set" (func $set (param i32 i32 i32 i32 i32)))
        (import "arrumo:plugin/store@0.2.0" "delete" (func $delete (param i32 i32)))
        (import "arrumo:plugin/store@0.2.0" "keys" (func $keys (param i32 i32 i32)))
        (memory (export "memory") 4)
        (global $top (mut i32) (i32.const 1024))
        (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32)
          (local $at i32)
          (local.set $at (i32.and (i32.add (global.get $top) (i32.const 7)) (i32.const -8)))
          (global.set $top (i32.add (local.get $at) (local.get 3)))
          (local.get $at))
        (func (export "invoke") (param $key i32) (param $len i32) (result i32)
          (call $get (local.get $key) (local.get $len) (i32.const 16))
          (call $set (local.get $key) (local.get $len) (local.get $key) (local.get $len) (i32.const 32))
          (if (i32.eq (i32.load8_u (local.get $key)) (i32.const 55)) (then unreachable))
          (i32.store8 (i32.const 64) (i32.const 91))
          (i32.store8 (i32.const 65) (i32.add (i32.const 48) (i32.load8_u (i32.const 16))))
          (i32.store8 (i32.const 66) (i32.const 44))
          (i32.store8 (i32.const 67) (i32.add (i32.const 48)
            (if (result i32) (i32.load8_u (i32.const 32))
              (then (i32.add (i32.const 1) (i32.load8_u (i32.const 33))))
              (else (i32.const 0)))))
          (i32.store8 (i32.const 68) (i32.const 93))
          (i32.store (i32.const 0) (i32.const 64))
          (i32.store (i32.const 4) (i32.const 5))
          (i32.const 0)))
    "#;

    fn component(guest: &str) -> Vec<u8> {
        component_from(INTERFACE, guest)
    }

    fn component_from(interface: &str, guest: &str) -> Vec<u8> {
        let mut module = wat::parse_str(guest).unwrap();
        let mut resolve = wit_parser::Resolve::default();
        let package = resolve.push_str("plugin.wit", interface).unwrap();
        let world = resolve
            .select_world(&[package], Some("sandboxed-plugin"))
            .unwrap();
        let utf8 = wit_component::StringEncoding::UTF8;
        wit_component::embed_component_metadata(&mut module, &resolve, world, utf8, false).unwrap();
        wit_component::ComponentEncoder::default()
            .module(&module)
            .unwrap()
            .validate(true)
            .encode()
            .unwrap()
    }

    fn package(id: &str, schema: u32, sandbox: Option<Value>, guest: &str) -> Vec<u8> {
        package_of(id, schema, sandbox, &component(guest))
    }

    fn package_of(id: &str, schema: u32, sandbox: Option<Value>, component: &[u8]) -> Vec<u8> {
        let mut backend = json!({"component": "backend.wasm"});
        if let Some(sandbox) = sandbox {
            backend["sandbox"] = sandbox;
        }
        let manifest = json!({
            "schemaVersion": schema, "id": id, "name": "Fixture", "description": "Fixture",
            "capabilities": {"keep": {"name": "Keep", "description": "Fixture"}},
            "code": {"backend": backend}
        });
        let mut package = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        package.start_file("manifest.json", options).unwrap();
        package.write_all(manifest.to_string().as_bytes()).unwrap();
        package.start_file("backend.wasm", options).unwrap();
        package.write_all(component).unwrap();
        package.finish().unwrap().into_inner()
    }

    /// Installs the guest with a store and gives its package digest.
    fn with_store(store: &WorkspaceStore, id: &str) -> String {
        let plugin =
            store.install_plugin_zip_on(&package(id, 20, Some(json!({"store": {}})), GUEST));
        plugin.package.unwrap().sha256
    }

    #[test]
    fn a_view_keeps_within_the_limits() {
        let mut view = StoreView::default();
        assert_eq!(view.get("a"), None);
        view.set("b/2".into(), vec![2]).unwrap();
        view.set("a".into(), vec![1]).unwrap();
        view.set("b/1".into(), vec![1]).unwrap();
        assert_eq!(view.get("a"), Some(vec![1]));
        assert_eq!(view.keys("b/"), ["b/1", "b/2"]);
        assert_eq!(view.keys(""), ["a", "b/1", "b/2"]);
        view.delete("a");
        view.delete("never-there");
        assert_eq!(view.get("a"), None);

        for key in ["", "a b", "tab\t", "ñ", &"k".repeat(MAX_KEY_BYTES + 1)] {
            assert_eq!(view.set(key.into(), vec![]), Err(StoreError::KeyInvalid));
        }
        view.set("k".repeat(MAX_KEY_BYTES), vec![]).unwrap();
        let large = vec![0; MAX_VALUE_BYTES + 1];
        assert_eq!(view.set("a".into(), large), Err(StoreError::ValueTooLarge));
    }

    #[test]
    fn a_view_is_full_by_keys_and_by_bytes() {
        let mut view = StoreView::default();
        for index in 0..MAX_KEYS {
            view.set(format!("key/{index}"), vec![]).unwrap();
        }
        assert_eq!(view.set("one-more".into(), vec![]), Err(StoreError::Full));
        // A key that is there can still change, and a deleted one makes room.
        view.set("key/0".into(), vec![7]).unwrap();
        view.delete("key/1");
        view.set("one-more".into(), vec![]).unwrap();

        let mut view = StoreView::default();
        let value = vec![0; MAX_VALUE_BYTES];
        let fit = MAX_STORE_BYTES / (MAX_VALUE_BYTES + 1);
        for index in 0..fit {
            view.set(char::from(b'a' + index as u8).into(), value.clone())
                .unwrap();
        }
        assert_eq!(view.set("z".into(), value.clone()), Err(StoreError::Full));
        // Replacing a value counts the new one in place of the old, not on top of it.
        view.set("a".into(), value).unwrap();
        assert_eq!(view.get("z"), None);
    }

    #[test]
    fn a_call_keeps_what_it_stored_only_when_it_answers() {
        let store = WorkspaceStore::open(":memory:").unwrap();
        with_store(&store, "fixture-store");
        let call = |input: &str| store.invoke_plugin_component("fixture-store", &json!(input));
        // The guest gets the input as JSON text, quotes included, and uses all of it as a key.
        assert_eq!(call("name").unwrap(), json!([0, 0]));
        assert_eq!(call("name").unwrap(), json!([1, 0]));
        assert_eq!(call("other").unwrap(), json!([0, 0]));
        let kept = store.plugin_store_view("fixture-store", None).unwrap();
        assert_eq!(kept.keys(""), [r#""name""#, r#""other""#]);
        assert_eq!(kept.get(r#""name""#), Some(br#""name""#.to_vec()));
        // The interface's errors reach the guest as their case: a space is not allowed in a key.
        assert_eq!(call("two words").unwrap(), json!([0, 1]));

        // A call that fails after its `set` leaves the store as it was.
        store
            .invoke_plugin_component("fixture-store", &json!(7))
            .unwrap_err();
        let kept = store.plugin_store_view("fixture-store", None).unwrap();
        assert_eq!(kept.keys(""), [r#""name""#, r#""other""#]);
    }

    #[test]
    fn each_workspace_and_the_whole_app_have_a_store_of_their_own() {
        let store = WorkspaceStore::open(":memory:").unwrap();
        let first = store.create("First").unwrap().id;
        let second = store.create("Second").unwrap().id;
        with_store(&store, "fixture-store");
        let input = json!("name");
        let in_workspace = |workspace| {
            store
                .invoke_plugin_in_workspace("fixture-store", workspace, &input)
                .unwrap()
        };
        assert_eq!(in_workspace(first), json!([0, 0]));
        assert_eq!(in_workspace(second), json!([0, 0]));
        assert_eq!(
            store
                .invoke_plugin_component("fixture-store", &input)
                .unwrap(),
            json!([0, 0])
        );
        assert_eq!(in_workspace(first), json!([1, 0]));

        // A workspace's store goes with the workspace; the others stay.
        store
            .0
            .execute("DELETE FROM workspaces WHERE id = ?1", [first])
            .unwrap();
        let keys = |workspace| {
            let view = store.plugin_store_view("fixture-store", workspace).unwrap();
            view.keys("").len()
        };
        assert_eq!(
            (keys(Some(first)), keys(Some(second)), keys(None)),
            (0, 1, 1)
        );
    }

    #[test]
    fn a_removed_plugin_leaves_no_store_for_the_next_one_with_its_id() {
        let store = WorkspaceStore::open(":memory:").unwrap();
        with_store(&store, "fixture-store");
        let call = || {
            store
                .invoke_plugin_component("fixture-store", &json!("name"))
                .unwrap()
        };
        assert_eq!(call(), json!([0, 0]));
        // Turning a plugin off keeps its data.
        store.set_plugin_active("fixture-store", false).unwrap();
        store.set_plugin_active("fixture-store", true).unwrap();
        assert_eq!(call(), json!([1, 0]));
        store
            .remove_installed_plugin_manifest("fixture-store")
            .unwrap();
        with_store(&store, "fixture-store");
        assert_eq!(call(), json!([0, 0]));
    }

    #[test]
    fn a_call_that_outlives_its_plugin_writes_nothing() {
        let store = WorkspaceStore::open(":memory:").unwrap();
        let digest = with_store(&store, "fixture-store");
        // A call began, and the creator removed the plugin before it answered.
        let mut view = store.plugin_store_view("fixture-store", None).unwrap();
        view.set("left-behind".into(), vec![1]).unwrap();
        store
            .remove_installed_plugin_manifest("fixture-store")
            .unwrap();
        let error = store
            .keep_plugin_store("fixture-store", &digest, None, &view, None)
            .unwrap_err();
        assert!(error.to_string().contains("removed"), "{error}");
        // The same package installed again starts empty, and can write.
        assert_eq!(with_store(&store, "fixture-store"), digest);
        let mut fresh = store.plugin_store_view("fixture-store", None).unwrap();
        assert!(fresh.keys("").is_empty());
        fresh.set("new".into(), vec![2]).unwrap();
        store
            .keep_plugin_store("fixture-store", &digest, None, &fresh, None)
            .unwrap();
        let kept = store.plugin_store_view("fixture-store", None).unwrap();
        assert_eq!(kept.keys(""), ["new"]);
    }

    /// A job's claim passed and another worker took the job: what the first run changed in the
    /// store is not kept, and what the second changes is.
    #[test]
    fn a_run_whose_job_was_claimed_again_writes_nothing() {
        let store = WorkspaceStore::open(":memory:").unwrap();
        let digest = with_store(&store, "fixture-store");
        store
            .0
            .execute(
                "INSERT INTO plugin_action_jobs
                 (id, plugin_id, action_id, package_sha256, input, state, attempt, lease_until)
                 VALUES ('job', 'fixture-store', 'run', ?1, '{}', 'running', 2, unixepoch() + 120)",
                [&digest],
            )
            .unwrap();
        let attempt = |attempt| {
            Some(Claim {
                job: "job",
                attempt,
            })
        };
        let mut view = store.plugin_store_view("fixture-store", None).unwrap();
        view.set("kept".into(), vec![1]).unwrap();
        let error = store
            .keep_plugin_store("fixture-store", &digest, None, &view, attempt(1))
            .unwrap_err();
        assert!(error.to_string().contains("claimed again"), "{error}");
        let stored = || store.plugin_store_view("fixture-store", None).unwrap();
        assert!(stored().keys("").is_empty());
        store
            .keep_plugin_store("fixture-store", &digest, None, &view, attempt(2))
            .unwrap();
        assert_eq!(stored().keys(""), ["kept"]);
    }

    /// The interface gains functions as patch versions. A backend built from a later text that
    /// uses only what this host offers must still run: the runtime matches names within 0.2.
    #[test]
    fn a_backend_built_from_a_later_patch_of_the_interface_runs() {
        let later = |text: &str| text.replace("@0.2.0", "@0.2.1");
        assert!(later(INTERFACE).contains("arrumo:plugin@0.2.1"));
        assert_eq!(later(GUEST).matches("store@0.2.1").count(), 4);
        let store = WorkspaceStore::open(":memory:").unwrap();
        let component = component_from(&later(INTERFACE), &later(GUEST));
        let declared = Some(json!({"store": {}}));
        store.install_plugin_zip_on(&package_of("fixture-later", 20, declared, &component));
        let call = |input: &str| store.invoke_plugin_component("fixture-later", &json!(input));
        assert_eq!(call("name").unwrap(), json!([0, 0]));
        assert_eq!(call("name").unwrap(), json!([1, 0]));
    }

    #[test]
    fn a_backend_that_did_not_declare_the_store_does_not_start() {
        let store = WorkspaceStore::open(":memory:").unwrap();
        for (id, schema, sandbox) in [
            ("fixture-plain", 19, None),
            (
                "fixture-limits",
                20,
                Some(json!({"limits": {"seconds": 2}})),
            ),
        ] {
            store.install_plugin_zip_on(&package(id, schema, sandbox, GUEST));
            let error = store
                .invoke_plugin_component(id, &json!("name"))
                .unwrap_err();
            assert!(error.to_string().contains("isolated runtime"), "{error}");
            assert!(
                store
                    .plugin_store_view(id, None)
                    .unwrap()
                    .keys("")
                    .is_empty()
            );
        }
    }

    #[test]
    fn calls_that_together_overfill_a_store_do_not_both_write() {
        let store = WorkspaceStore::open(":memory:").unwrap();
        let digest = with_store(&store, "fixture-store");
        let fill = |from: usize| {
            let mut view = store.plugin_store_view("fixture-store", None).unwrap();
            for index in from..from + MAX_KEYS / 2 + 1 {
                view.set(format!("key/{index}"), vec![]).unwrap();
            }
            view
        };
        // Both calls began with an empty store, and each fits alone.
        let (first, second) = (fill(0), fill(1000));
        store
            .keep_plugin_store("fixture-store", &digest, None, &first, None)
            .unwrap();
        let error = store
            .keep_plugin_store("fixture-store", &digest, None, &second, None)
            .unwrap_err();
        assert!(error.to_string().contains("full"), "{error}");
        let kept = store.plugin_store_view("fixture-store", None).unwrap();
        assert_eq!(kept.keys("").len(), MAX_KEYS / 2 + 1);
        assert!(kept.keys("key/1000").is_empty());
    }

    #[test]
    fn a_sandbox_needs_schema_twenty_and_stays_within_the_maximums() {
        let store = WorkspaceStore::open(":memory:").unwrap();
        let installed = std::cell::Cell::new(0);
        let install = |schema, sandbox: Value| {
            installed.set(installed.get() + 1);
            let id = format!("fixture-{}", installed.get());
            store.install_plugin_zip(package(&id, schema, Some(sandbox), GUEST).as_slice())
        };
        for allowed in [
            json!({}),
            json!({"store": {}}),
            json!({"limits": {"memoryMiB": 256, "seconds": 60}}),
            json!({"limits": {"seconds": 1}, "store": {}}),
        ] {
            install(20, allowed.clone()).unwrap_or_else(|error| panic!("{allowed}: {error}"));
        }
        assert!(install(19, json!({"store": {}})).is_err());
        for refused in [
            json!({"limits": {}}),
            json!({"limits": {"memoryMiB": 257}}),
            json!({"limits": {"memoryMiB": 0}}),
            json!({"limits": {"seconds": 61}}),
            json!({"limits": {"seconds": 1.5}}),
            json!({"limits": {"fuel": 1}}),
            json!({"limits": null}),
            json!({"store": {"reason": "why"}}),
            json!({"store": null}),
            json!({"files": {}}),
        ] {
            assert!(install(20, refused.clone()).is_err(), "{refused}");
        }
    }
}
