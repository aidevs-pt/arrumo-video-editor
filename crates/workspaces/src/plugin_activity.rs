use std::{io, time::Duration};

use rusqlite::params;
use serde::Serialize;

use crate::{WorkspaceStore, because, report_error};

/// Entries kept for each plugin. Older ones go as new ones arrive, so a caller that repeats a
/// call cannot grow the database, and one plugin cannot push out another's entries.
const KEPT_PER_PLUGIN: i64 = 200;
const LISTED: i64 = 50;

/// How a call of a plugin's backend ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CallOutcome {
    Answered,
    OutOfTime,
    /// The work counted the same on every computer ran out.
    OutOfWork,
    /// Its folder went over its size, or the disk is nearly full.
    OutOfDisk,
    /// Stopped by the app: its plugin was removed, replaced or turned off, or its job is no
    /// longer this attempt's.
    Unwanted,
    Failed,
}

impl CallOutcome {
    fn name(self) -> &'static str {
        match self {
            Self::Answered => "answered",
            Self::OutOfTime => "out_of_time",
            Self::OutOfWork => "out_of_work",
            Self::OutOfDisk => "out_of_disk",
            Self::Unwanted => "stopped",
            Self::Failed => "failed",
        }
    }
}

/// One run of a plugin's backend, as the activity record keeps it.
pub(crate) struct PluginCall<'a> {
    pub plugin_id: &'a str,
    pub package_sha256: &'a str,
    pub workspace_id: Option<i64>,
    pub action_id: Option<&'a str>,
    pub outcome: CallOutcome,
    pub took: Duration,
    pub input_bytes: usize,
    pub output_bytes: Option<usize>,
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginActivity {
    id: i64,
    plugin_id: String,
    package_sha256: String,
    workspace_id: Option<i64>,
    kind: String,
    subject: Option<String>,
    outcome: String,
    duration_ms: i64,
    bytes_in: i64,
    bytes_out: Option<i64>,
    at: i64,
}

impl WorkspaceStore {
    /// Keeps a call in the activity record. A call changes nothing outside the plugin, so one
    /// that cannot be recorded is reported and still answers.
    pub(crate) fn record_plugin_call(&self, call: &PluginCall) {
        if let Err(error) = self.keep_plugin_call(call) {
            report_error("plugins", &error, &[("step", "record activity")]);
        }
    }

    fn keep_plugin_call(&self, call: &PluginCall) -> io::Result<()> {
        let size = |bytes: usize| i64::try_from(bytes).unwrap_or(i64::MAX);
        self.0
            .execute(
                "INSERT INTO plugin_activity
                    (plugin_id, package_sha256, workspace_id, kind, subject, outcome, duration_ms, bytes_in, bytes_out)
                 VALUES (?1, ?2, ?3, 'call', ?4, ?5, ?6, ?7, ?8)",
                params![
                    call.plugin_id,
                    call.package_sha256,
                    call.workspace_id,
                    call.action_id,
                    call.outcome.name(),
                    i64::try_from(call.took.as_millis()).unwrap_or(i64::MAX),
                    size(call.input_bytes),
                    call.output_bytes.map(size),
                ],
            )
            .map_err(because("Could not record plugin activity"))?;
        self.0
            .execute(
                "DELETE FROM plugin_activity WHERE plugin_id = ?1 AND id <= (
                    SELECT id FROM plugin_activity WHERE plugin_id = ?1
                    ORDER BY id DESC LIMIT 1 OFFSET ?2)",
                params![call.plugin_id, KEPT_PER_PLUGIN],
            )
            .map_err(because("Could not trim plugin activity"))?;
        Ok(())
    }

    /// The newest entries, of one plugin or of all, newest first.
    pub fn plugin_activity(&self, plugin_id: Option<&str>) -> io::Result<Vec<PluginActivity>> {
        let unavailable = || because("Could not read plugin activity");
        let mut query = self
            .0
            .prepare(
                "SELECT id, plugin_id, package_sha256, workspace_id, kind, subject, outcome,
                        duration_ms, bytes_in, bytes_out, at
                 FROM plugin_activity WHERE ?1 IS NULL OR plugin_id = ?1
                 ORDER BY id DESC LIMIT ?2",
            )
            .map_err(unavailable())?;
        query
            .query_map(params![plugin_id, LISTED], |row| {
                Ok(PluginActivity {
                    id: row.get(0)?,
                    plugin_id: row.get(1)?,
                    package_sha256: row.get(2)?,
                    workspace_id: row.get(3)?,
                    kind: row.get(4)?,
                    subject: row.get(5)?,
                    outcome: row.get(6)?,
                    duration_ms: row.get(7)?,
                    bytes_in: row.get(8)?,
                    bytes_out: row.get(9)?,
                    at: row.get(10)?,
                })
            })
            .map_err(unavailable())?
            .collect::<rusqlite::Result<_>>()
            .map_err(unavailable())
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Write};

    use serde_json::json;

    use super::*;
    use crate::plugin_runtime::tests::ECHO;

    const LOOPS: &str = "(loop $spin (br $spin)) i32.const 0))";

    fn install(store: &WorkspaceStore, id: &str, guest: &str) {
        let mut package = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        package.start_file("manifest.json", options).unwrap();
        let manifest = json!({
            "schemaVersion": 3, "id": id, "name": "Fixture", "description": "Fixture",
            "capabilities": {"echo": {"name": "Echo", "description": "Fixture"}},
            "code": {"backend": {"component": "backend.wasm"}}
        });
        package.write_all(manifest.to_string().as_bytes()).unwrap();
        package.start_file("backend.wasm", options).unwrap();
        package.write_all(&wat::parse_str(guest).unwrap()).unwrap();
        store.install_plugin_zip_on(&package.finish().unwrap().into_inner());
    }

    fn call(plugin_id: &str) -> PluginCall<'_> {
        PluginCall {
            plugin_id,
            package_sha256: "0000000000000000000000000000000000000000000000000000000000000000",
            workspace_id: None,
            action_id: None,
            outcome: CallOutcome::Answered,
            took: Duration::from_millis(3),
            input_bytes: 2,
            output_bytes: Some(2),
        }
    }

    #[test]
    fn keeps_how_each_call_ended_and_nothing_it_carried() {
        let store = WorkspaceStore::open(":memory:").unwrap();
        let workspace = store.create("Studio").unwrap().id;
        install(&store, "fixture-echo", ECHO);
        install(
            &store,
            "fixture-loops",
            &ECHO.replace("i32.const 0))", LOOPS),
        );
        let input = json!({"secret": "MARKER-7f3a"});
        assert!(store.plugin_activity(None).unwrap().is_empty());
        store
            .invoke_plugin_in_workspace("fixture-echo", workspace, &input)
            .unwrap();
        store
            .invoke_plugin_component("fixture-loops", &input)
            .unwrap_err();
        // A plugin that is not installed ran nothing, so it leaves nothing.
        store
            .invoke_plugin_component("fixture-absent", &input)
            .unwrap_err();

        let entries = json!(store.plugin_activity(None).unwrap());
        let sent = input.to_string().len();
        assert_eq!(entries.as_array().unwrap().len(), 2);
        let [stopped, answered] = [&entries[0], &entries[1]];
        assert_eq!(answered["pluginId"], "fixture-echo");
        assert_eq!(answered["workspaceId"], workspace);
        assert_eq!(answered["kind"], "call");
        assert_eq!(answered["outcome"], "answered");
        assert_eq!(answered["bytesIn"], sent);
        assert_eq!(answered["bytesOut"], sent);
        assert_eq!(answered["packageSha256"].as_str().unwrap().len(), 64);
        assert_eq!(stopped["pluginId"], "fixture-loops");
        assert_eq!(stopped["workspaceId"], json!(null));
        assert_eq!(stopped["outcome"], "out_of_work");
        assert_eq!(stopped["bytesOut"], json!(null));
        assert!(!entries.to_string().contains("MARKER"));

        let only = store.plugin_activity(Some("fixture-loops")).unwrap();
        assert_eq!(only.len(), 1);
    }

    #[test]
    fn outlives_its_plugin_and_its_workspace() {
        let store = WorkspaceStore::open(":memory:").unwrap();
        let workspace = store.create("Studio").unwrap().id;
        install(&store, "fixture-echo", ECHO);
        store
            .invoke_plugin_in_workspace("fixture-echo", workspace, &json!(1))
            .unwrap();
        store
            .remove_installed_plugin_manifest("fixture-echo")
            .unwrap();
        store
            .0
            .execute("DELETE FROM workspaces WHERE id = ?1", [workspace])
            .unwrap();
        let entries = json!(store.plugin_activity(Some("fixture-echo")).unwrap());
        assert_eq!(entries[0]["workspaceId"], workspace);
        assert_eq!(entries.as_array().unwrap().len(), 1);
    }

    #[test]
    fn keeps_a_limited_number_for_each_plugin() {
        let store = WorkspaceStore::open(":memory:").unwrap();
        store.record_plugin_call(&call("quiet"));
        for _ in 0..KEPT_PER_PLUGIN + 5 {
            store.record_plugin_call(&call("busy"));
        }
        let kept = |plugin: &str| -> i64 {
            store
                .0
                .query_row(
                    "SELECT count(*) FROM plugin_activity WHERE plugin_id = ?1",
                    [plugin],
                    |row| row.get(0),
                )
                .unwrap()
        };
        assert_eq!(kept("busy"), KEPT_PER_PLUGIN);
        assert_eq!(kept("quiet"), 1);
        let listed = store.plugin_activity(Some("busy")).unwrap();
        assert_eq!(listed.len() as i64, LISTED);
        // The newest are the ones kept and listed first.
        assert_eq!(listed[0].id, KEPT_PER_PLUGIN + 6);
    }
}
