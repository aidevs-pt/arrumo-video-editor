use std::io;

use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::{MAX_PLUGIN_IO_BYTES, PluginActionScope, WorkspaceStore, because};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginActionJobRequest {
    pub id: String,
    pub workspace_id: Option<i64>,
    pub plugin_id: String,
    pub action_id: String,
    pub package_sha256: String,
    pub input: Value,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginActionJob {
    id: String,
    workspace_id: Option<i64>,
    plugin_id: String,
    action_id: String,
    package_sha256: String,
    state: String,
    attempt: i64,
    result: Option<Value>,
}

/// How long a claim on a job lasts unless it is renewed. A job whose claim has passed is
/// claimed again: its app was closed or killed while it ran.
const CLAIM_SECONDS: i64 = 120;
/// A running job renews its claim once less than this is left of it.
const RENEW_BELOW_SECONDS: i64 = 90;

/// A claim on a job: the job, and which of its attempts made the claim.
#[derive(Clone, Copy)]
pub(crate) struct Claim<'a> {
    pub(crate) job: &'a str,
    pub(crate) attempt: i64,
}

impl Claim<'_> {
    /// Whether the job is still running as this attempt.
    pub(crate) fn holds(&self, database: &rusqlite::Connection) -> io::Result<bool> {
        database
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM plugin_action_jobs
                 WHERE id = ?1 AND attempt = ?2 AND state = 'running')",
                params![self.job, self.attempt],
                |row| row.get(0),
            )
            .map_err(job_error)
    }
}

impl WorkspaceStore {
    /// Whether a running job is still this attempt's, with its claim renewed if it is. Asked
    /// while the job's call runs; `false` stops the call.
    pub(crate) fn hold_plugin_job_claim(&self, claim: Claim<'_>) -> io::Result<bool> {
        let left: Option<Option<i64>> = self
            .0
            .query_row(
                "SELECT lease_until - unixepoch() FROM plugin_action_jobs
                 WHERE id = ?1 AND attempt = ?2 AND state = 'running'",
                params![claim.job, claim.attempt],
                |row| row.get(0),
            )
            .optional()
            .map_err(job_error)?;
        let Some(left) = left else {
            return Ok(false);
        };
        if left.is_some_and(|left| left >= RENEW_BELOW_SECONDS) {
            return Ok(true);
        }
        // Guarded like the read: a claim that passed and was taken between the two is not
        // taken back.
        let renewed = self
            .0
            .execute(
                "UPDATE plugin_action_jobs SET lease_until = unixepoch() + ?3
                 WHERE id = ?1 AND attempt = ?2 AND state = 'running'",
                params![claim.job, claim.attempt, CLAIM_SECONDS],
            )
            .map_err(job_error)?;
        Ok(renewed == 1)
    }

    pub fn queue_plugin_action_job(
        &self,
        request: &PluginActionJobRequest,
    ) -> io::Result<PluginActionJob> {
        let input = serde_json::to_string(&request.input).map_err(job_error)?;
        let envelope = serde_json::to_vec(&serde_json::json!({
            "action": request.action_id, "input": request.input,
        }))
        .map_err(job_error)?;
        if envelope.len() > MAX_PLUGIN_IO_BYTES {
            return Err(io::Error::other(
                "Plugin job input exceeds the action limit",
            ));
        }
        let job_id: Uuid = request
            .id
            .parse()
            .map_err(because("Invalid plugin job ID"))?;
        let id = job_id.to_string();
        let transaction = Transaction::new_unchecked(&self.0, TransactionBehavior::Immediate)
            .map_err(job_error)?;
        let existing: Option<bool> = transaction
            .query_row(
                "SELECT workspace_id IS ?2 AND plugin_id = ?3 AND action_id = ?4
                    AND package_sha256 = ?5 AND input = ?6 FROM plugin_action_jobs WHERE id = ?1",
                params![
                    id,
                    request.workspace_id,
                    request.plugin_id,
                    request.action_id,
                    request.package_sha256,
                    input
                ],
                |row| row.get(0),
            )
            .optional()
            .map_err(job_error)?;
        if let Some(same) = existing {
            if !same {
                return Err(io::Error::other(
                    "Plugin job ID already belongs to a different request",
                ));
            }
            return self.plugin_action_job(request.workspace_id, job_id);
        }
        let package =
            self.resolve_plugin_package(&request.plugin_id, Some(&request.package_sha256))?;
        let action = package
            .manifest
            .actions
            .as_ref()
            .and_then(|actions| actions.iter().find(|action| action.id == request.action_id))
            .ok_or_else(|| io::Error::other("Plugin action job requires a declared action"))?;
        if (action.scope == PluginActionScope::Workspace) != request.workspace_id.is_some() {
            return Err(io::Error::other("Plugin action requires a different scope"));
        }
        transaction.execute(
            "INSERT INTO plugin_action_jobs(id, workspace_id, plugin_id, action_id, package_sha256, input)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![id, request.workspace_id, request.plugin_id, request.action_id, request.package_sha256, input],
        ).map_err(job_error)?;
        transaction.commit().map_err(job_error)?;
        self.plugin_action_job(request.workspace_id, job_id)
    }

    pub fn plugin_action_job(
        &self,
        workspace_id: Option<i64>,
        id: Uuid,
    ) -> io::Result<PluginActionJob> {
        self.0.query_row(
            "SELECT id, workspace_id, plugin_id, action_id, package_sha256, state, attempt, result
             FROM plugin_action_jobs WHERE id = ?1 AND workspace_id IS ?2",
            params![id.to_string(), workspace_id],
            read_job,
        ).map_err(job_error)
    }

    pub fn list_plugin_action_jobs(
        &self,
        workspace_id: Option<i64>,
    ) -> io::Result<Vec<PluginActionJob>> {
        let mut query = self.0.prepare(
            "SELECT id, workspace_id, plugin_id, action_id, package_sha256, state, attempt, result
             FROM plugin_action_jobs WHERE workspace_id IS ?1 ORDER BY created_at DESC, rowid DESC LIMIT 10",
        ).map_err(job_error)?;
        query
            .query_map([workspace_id], read_job)
            .map_err(job_error)?
            .collect::<rusqlite::Result<_>>()
            .map_err(job_error)
    }

    pub fn process_next_plugin_action_job(&self) -> io::Result<Option<PluginActionJob>> {
        self.claim_and_run_plugin_action_job(None, None)
    }

    pub fn process_plugin_action_job(
        &self,
        workspace_id: Option<i64>,
        id: Uuid,
    ) -> io::Result<PluginActionJob> {
        match self.claim_and_run_plugin_action_job(Some(id), workspace_id)? {
            Some(job) => Ok(job),
            None => self.plugin_action_job(workspace_id, id),
        }
    }

    fn claim_and_run_plugin_action_job(
        &self,
        id: Option<Uuid>,
        workspace_id: Option<i64>,
    ) -> io::Result<Option<PluginActionJob>> {
        // The worker polls twice a second; reading first keeps it from taking the write lock
        // when nothing is waiting.
        let waiting: bool = self
            .0
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM plugin_action_jobs
                 WHERE (?1 IS NULL OR (id = ?1 AND workspace_id IS ?2))
                     AND (state = 'queued' OR (state = 'running' AND lease_until <= unixepoch())))",
                params![id.map(|id| id.to_string()), workspace_id],
                |row| row.get(0),
            )
            .map_err(job_error)?;
        if !waiting {
            return Ok(None);
        }
        let claim = self
            .0
            .query_row(
                "UPDATE plugin_action_jobs
             SET state = 'running', attempt = attempt + 1, lease_until = unixepoch() + ?3
             WHERE id = (
                 SELECT id FROM plugin_action_jobs
                 WHERE (?1 IS NULL OR (id = ?1 AND workspace_id IS ?2))
                     AND (state = 'queued' OR (state = 'running' AND lease_until <= unixepoch()))
                 ORDER BY created_at, rowid LIMIT 1
             )
             RETURNING id, workspace_id, plugin_id, action_id, package_sha256, input, attempt",
                params![id.map(|id| id.to_string()), workspace_id, CLAIM_SECONDS],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<i64>>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, String>(5)?,
                        row.get::<_, i64>(6)?,
                    ))
                },
            )
            .optional()
            .map_err(job_error)?;
        let Some((id, workspace_id, plugin, action, digest, input, attempt)) = claim else {
            return Ok(None);
        };
        let input = serde_json::from_str::<Value>(&input).map_err(job_error)?;
        let claim = Claim { job: &id, attempt };
        let (state, result) = match self.invoke_claimed_plugin_action(
            &plugin,
            &action,
            &digest,
            workspace_id,
            &input,
            claim,
        ) {
            Ok(result) => (
                "completed",
                serde_json::to_string(&result).map_err(job_error)?,
            ),
            Err(error) => {
                crate::report_error(
                    "plugin_action",
                    &error,
                    &[("plugin", &plugin), ("action", &action)],
                );
                ("failed", serde_json::json!({"error": "Plugin action could not run for the reviewed package"}).to_string())
            }
        };
        self.0
            .execute(
                "UPDATE plugin_action_jobs SET state = ?4, result = ?5, lease_until = NULL
                 WHERE id = ?1 AND workspace_id IS ?2 AND attempt = ?3 AND state = 'running'",
                params![id, workspace_id, attempt, state, result],
            )
            .map_err(job_error)?;
        let id = id.parse().map_err(job_error)?;
        self.plugin_action_job(workspace_id, id).map(Some)
    }
}

fn read_job(row: &rusqlite::Row<'_>) -> rusqlite::Result<PluginActionJob> {
    let result: Option<String> = row.get(7)?;
    Ok(PluginActionJob {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        plugin_id: row.get(2)?,
        action_id: row.get(3)?,
        package_sha256: row.get(4)?,
        state: row.get(5)?,
        attempt: row.get(6)?,
        result: result
            .map(|value| {
                serde_json::from_str(&value).map_err(|error| {
                    rusqlite::Error::FromSqlConversionFailure(
                        0,
                        rusqlite::types::Type::Text,
                        error.into(),
                    )
                })
            })
            .transpose()?,
    })
}

#[derive(Debug)]
struct JobError(Option<Box<dyn std::error::Error + Send + Sync>>);

impl std::fmt::Display for JobError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Could not access plugin action job")
    }
}

impl std::error::Error for JobError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.0.as_deref().map(|cause| cause as _)
    }
}

/// Keeps the cause as the source, so crash reports show it while messages stay generic.
fn job_error(cause: impl std::error::Error + Send + Sync + 'static) -> io::Error {
    io::Error::other(JobError(Some(Box::new(cause))))
}

#[cfg(test)]
mod tests {
    use std::{sync::Barrier, thread};

    use super::*;

    #[test]
    fn workers_open_and_poll_past_a_writer_and_busy_claims_keep_their_cause() {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("workspaces.sqlite");
        let store = WorkspaceStore::open(&database).unwrap();
        let journal: String = store
            .0
            .pragma_query_value(None, "journal_mode", |row| row.get(0))
            .unwrap();
        assert_eq!(journal, "wal");
        store.0.busy_timeout(std::time::Duration::ZERO).unwrap();
        let writer = rusqlite::Connection::open(&database).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        let started = std::time::Instant::now();
        WorkspaceStore::open(&database).unwrap();
        assert!(
            started.elapsed() < std::time::Duration::from_secs(2),
            "an up-to-date database opens without waiting for the writer"
        );

        assert!(store.process_next_plugin_action_job().unwrap().is_none());

        writer.execute_batch("COMMIT").unwrap();
        store
            .0
            .execute(
                "INSERT INTO plugin_action_jobs (id, plugin_id, action_id, package_sha256, input)
             VALUES (?1, 'missing-plugin', 'example', ?2, '{}')",
                params![Uuid::new_v4().to_string(), "0".repeat(64)],
            )
            .unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        let Err(error) = store.process_next_plugin_action_job() else {
            panic!("a claim must wait for the writer");
        };
        assert_eq!(error.to_string(), "Could not access plugin action job");
        assert!(crate::is_database_busy(&error));
    }

    #[test]
    fn workers_claim_one_attempt_and_recover_only_expired_leases() {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("workspaces.sqlite");
        let store = WorkspaceStore::open(&database).unwrap();
        let other_worker = WorkspaceStore::open(&database).unwrap();
        let queued = Uuid::new_v4();
        let leased = Uuid::new_v4();
        for id in [leased, queued] {
            store.0.execute(
                "INSERT INTO plugin_action_jobs (id, plugin_id, action_id, package_sha256, input)
                 VALUES (?1, 'missing-plugin', 'example', ?2, '{}')",
                params![id.to_string(), "0".repeat(64)],
            ).unwrap();
        }
        store.0.execute(
            "UPDATE plugin_action_jobs SET state = 'running', attempt = 1, lease_until = unixepoch() + 120
             WHERE id = ?1",
            [leased.to_string()],
        ).unwrap();

        let barrier = Barrier::new(2);
        let claimed = thread::scope(|scope| {
            let run = |worker: WorkspaceStore| {
                barrier.wait();
                worker.process_next_plugin_action_job().unwrap()
            };
            let first_worker = WorkspaceStore::open(&database).unwrap();
            let first = scope.spawn(move || run(first_worker));
            let second = scope.spawn(move || run(other_worker));
            [first.join().unwrap(), second.join().unwrap()]
        });
        let claimed: Vec<_> = claimed.into_iter().flatten().collect();
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].id, queued.to_string());
        assert_eq!(claimed[0].attempt, 1);
        assert_eq!(claimed[0].state, "failed");
        assert_eq!(
            store.plugin_action_job(None, leased).unwrap().state,
            "running"
        );

        store
            .0
            .execute(
                "UPDATE plugin_action_jobs SET lease_until = unixepoch() - 1 WHERE id = ?1",
                [leased.to_string()],
            )
            .unwrap();
        let recovered = store.process_next_plugin_action_job().unwrap().unwrap();
        assert_eq!(recovered.id, leased.to_string());
        assert_eq!(recovered.attempt, 2);
        assert!(store.process_next_plugin_action_job().unwrap().is_none());
    }
}
