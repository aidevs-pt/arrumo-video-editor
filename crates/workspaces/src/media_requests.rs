//! Media a plan or a revision orders above the usual amounts. Nothing is ordered until the
//! creator answers: the run pauses with a request the app, the CLI, MCP and A2A can read and
//! answer. The answer joins the run's snapshot, so the rest of the run and a re-run follow it.

use std::{collections::BTreeMap, error::Error, fmt};

use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{MediaOrderMode, WorkspaceStore};

/// How much new media one video may order, chosen for the video up front or answered when asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaOrders {
    /// Up to the usual amounts, the most important pieces first.
    Usual,
    /// Everything the agent orders.
    All,
    /// No new media.
    None,
}

/// What a step does with the agent's orders.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum MediaChoice {
    /// Make up to the usual amounts and ask before more.
    #[default]
    Ask,
    Usual,
    All,
    None,
}

impl MediaChoice {
    /// The video's own choice, else the app setting.
    pub(crate) fn for_run(snapshot: &Value, mode: MediaOrderMode) -> Self {
        match serde_json::from_value(snapshot["options"]["media_orders"].clone()) {
            Ok(MediaOrders::Usual) => Self::Usual,
            Ok(MediaOrders::All) => Self::All,
            Ok(MediaOrders::None) => Self::None,
            Err(_) => match mode {
                MediaOrderMode::Ask => Self::Ask,
                MediaOrderMode::MakeAll => Self::All,
                MediaOrderMode::None => Self::None,
            },
        }
    }
}

/// The agent's orders that can be made, counted by kind.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Counted {
    pub pieces: usize,
    pub clips: usize,
    pub kinds: BTreeMap<String, usize>,
}

impl Counted {
    pub(crate) fn of<'a>(orders: impl IntoIterator<Item = &'a Value>, kinds: &[&str]) -> Self {
        let mut counted = Self::default();
        for order in orders {
            let kind = order["kind"].as_str().unwrap_or_default();
            let prompt = order["prompt"].as_str().unwrap_or_default().trim();
            if prompt.is_empty() || !kinds.contains(&kind) {
                continue;
            }
            counted.pieces += 1;
            counted.clips += usize::from(kind == "clip");
            *counted.kinds.entry(kind.to_owned()).or_default() += 1;
        }
        counted
    }

    pub(crate) fn above(&self, usual_pieces: usize, usual_clips: usize) -> bool {
        self.pieces > usual_pieces || self.clips > usual_clips
    }
}

/// The orders to make, in the agent's order: those that can be made, up to `limit` pieces and
/// clips when there is one.
pub(crate) fn within<'a>(
    orders: &'a [Value],
    kinds: &[&str],
    limit: Option<(usize, usize)>,
) -> Vec<&'a Value> {
    let (mut pieces, mut clips) = (0, 0);
    let mut kept = Vec::new();
    for order in orders {
        let kind = order["kind"].as_str().unwrap_or_default();
        if order["prompt"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .is_empty()
            || !kinds.contains(&kind)
        {
            continue;
        }
        if let Some((most, most_clips)) = limit {
            if pieces == most {
                break;
            }
            if kind == "clip" {
                if clips == most_clips {
                    continue;
                }
                clips += 1;
            }
        }
        pieces += 1;
        kept.push(order);
    }
    kept
}

/// What to make of orders that were counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MediaDecision {
    /// Make every order.
    All,
    /// Make up to the usual amounts; `trimmed` when the agent ordered more.
    Usual { trimmed: bool },
    /// Pause and ask the creator.
    Ask,
}

pub(crate) fn decide(
    choice: MediaChoice,
    counted: &Counted,
    (usual_pieces, usual_clips): (usize, usize),
    autopilot: bool,
) -> MediaDecision {
    let above = counted.above(usual_pieces, usual_clips);
    match choice {
        MediaChoice::All => MediaDecision::All,
        MediaChoice::None => MediaDecision::Usual { trimmed: false },
        MediaChoice::Usual => MediaDecision::Usual { trimmed: above },
        MediaChoice::Ask if !above => MediaDecision::All,
        // Nobody is there to answer, so the run keeps to the usual amounts and says so.
        MediaChoice::Ask if autopilot => MediaDecision::Usual { trimmed: true },
        MediaChoice::Ask => MediaDecision::Ask,
    }
}

/// The run paused to ask about media; the step stops without failing.
#[derive(Debug)]
pub(crate) struct AwaitingMediaAnswer;

impl fmt::Display for AwaitingMediaAnswer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("The run is waiting for an answer about new media")
    }
}

impl Error for AwaitingMediaAnswer {}

pub(crate) fn is_awaiting_answer(error: &(dyn Error + 'static)) -> bool {
    crate::quiet_process::error_sources(error).any(|error| error.is::<AwaitingMediaAnswer>())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MediaRequest {
    pub id: i64,
    pub run_id: i64,
    /// The video's title.
    pub title: String,
    /// `assets` for the asset plan, `preview` for a revision.
    pub stage: String,
    pub pieces: u32,
    pub clips: u32,
    pub usual_pieces: u32,
    pub usual_clips: u32,
    /// Pieces by kind: music, soundEffect, image, clip, animation.
    pub kinds: BTreeMap<String, u32>,
    pub created_at: i64,
}

/// The creator's answer to a [`MediaRequest`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaAnswer {
    /// Make everything, for the rest of this video.
    All,
    /// Keep to the usual amounts, for the rest of this video.
    Usual,
}

const REQUEST_COLUMNS: &str =
    "request.id, request.run_id, request.stage, request.pieces, request.clips,
     request.usual_pieces, request.usual_clips, request.kinds_json, request.created_at,
     coalesce(run.display_title, json_extract(run.snapshot_json, '$.draft.title'), '')";

fn read_request(row: &rusqlite::Row<'_>) -> rusqlite::Result<MediaRequest> {
    Ok(MediaRequest {
        id: row.get(0)?,
        run_id: row.get(1)?,
        stage: row.get(2)?,
        pieces: row.get(3)?,
        clips: row.get(4)?,
        usual_pieces: row.get(5)?,
        usual_clips: row.get(6)?,
        kinds: crate::format_deliveries::read_settings(row.get(7)?, 7)?,
        created_at: row.get(8)?,
        title: row.get(9)?,
    })
}

impl WorkspaceStore {
    /// The question a paused run is waiting on, if any.
    pub fn pending_media_request(
        &self,
        workspace_id: i64,
        run_id: i64,
    ) -> rusqlite::Result<Option<MediaRequest>> {
        self.0
            .query_row(
                &format!(
                    "SELECT {REQUEST_COLUMNS} FROM media_requests AS request
                     JOIN generation_runs AS run ON run.id = request.run_id
                     WHERE request.workspace_id = ?1 AND request.run_id = ?2
                       AND request.answer IS NULL AND run.state = 'paused'
                     ORDER BY request.id DESC LIMIT 1"
                ),
                params![workspace_id, run_id],
                read_request,
            )
            .optional()
    }

    /// Every question the workspace's paused runs are waiting on, oldest first.
    pub fn pending_media_requests(&self, workspace_id: i64) -> rusqlite::Result<Vec<MediaRequest>> {
        self.0
            .prepare(&format!(
                "SELECT {REQUEST_COLUMNS} FROM media_requests AS request
                 JOIN generation_runs AS run ON run.id = request.run_id
                 WHERE request.workspace_id = ?1 AND request.answer IS NULL AND run.state = 'paused'
                 ORDER BY request.id"
            ))?
            .query_map([workspace_id], read_request)?
            .collect()
    }

    /// Records the answer in the run's snapshot and queues the run again. `stop_asking` also
    /// makes everything without asking from now on, for every video.
    pub fn answer_media_request(
        &self,
        workspace_id: i64,
        run_id: i64,
        request_id: i64,
        answer: MediaAnswer,
        stop_asking: bool,
    ) -> rusqlite::Result<()> {
        let tx = Transaction::new_unchecked(&self.0, TransactionBehavior::Immediate)?;
        let orders = match answer {
            MediaAnswer::All => "all",
            MediaAnswer::Usual => "usual",
        };
        tx.query_row(
            "UPDATE media_requests SET answer = ?4
             WHERE workspace_id = ?1 AND run_id = ?2 AND id = ?3 AND answer IS NULL
               AND id = (SELECT max(id) FROM media_requests WHERE run_id = ?2)
             RETURNING id",
            params![workspace_id, run_id, request_id, orders],
            |_| Ok(()),
        )?;
        tx.query_row(
            "UPDATE generation_runs
             SET state = 'queued', lease_until = NULL,
                 snapshot_json = json_set(snapshot_json, '$.options.media_orders', ?3)
             WHERE workspace_id = ?1 AND id = ?2 AND state = 'paused' AND pending_review_id IS NULL
             RETURNING id",
            params![workspace_id, run_id, orders],
            |_| Ok(()),
        )?;
        if stop_asking {
            tx.execute(
                "INSERT INTO media_order_limits (id, mode) VALUES (1, 'make_all')
                 ON CONFLICT(id) DO UPDATE SET mode = 'make_all'",
                [],
            )?;
        }
        tx.commit()
    }

    /// Pauses the run on a question about media above the usual amounts, replacing an earlier
    /// unanswered one. Fails with [`AwaitingMediaAnswer`] so the step stops without failing.
    pub(crate) fn ask_about_media(
        &self,
        (workspace_id, run_id, attempt): (i64, i64, i64),
        stage: &str,
        counted: &Counted,
        (usual_pieces, usual_clips): (usize, usize),
    ) -> Result<(), Box<dyn Error>> {
        let tx = Transaction::new_unchecked(&self.0, TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM media_requests WHERE run_id = ?1 AND answer IS NULL",
            [run_id],
        )?;
        tx.execute(
            "INSERT INTO media_requests
             (workspace_id, run_id, stage, pieces, clips, usual_pieces, usual_clips, kinds_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                workspace_id,
                run_id,
                stage,
                counted.pieces as i64,
                counted.clips as i64,
                usual_pieces as i64,
                usual_clips as i64,
                serde_json::to_string(&counted.kinds)?,
            ],
        )?;
        tx.query_row(
            "UPDATE generation_runs SET state = 'paused', lease_until = NULL
             WHERE workspace_id = ?1 AND id = ?2 AND attempt = ?3 AND state = 'running'
             RETURNING id",
            params![workspace_id, run_id, attempt],
            |_| Ok(()),
        )?;
        tx.commit()?;
        Err(AwaitingMediaAnswer.into())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn counted(pieces: usize, clips: usize) -> Counted {
        Counted {
            pieces,
            clips,
            kinds: BTreeMap::new(),
        }
    }

    #[test]
    fn only_orders_that_can_be_made_count() {
        let orders = [
            json!({"kind": "clip", "prompt": "a harbour at dawn"}),
            json!({"kind": "image", "prompt": "a lighthouse"}),
            json!({"kind": "image", "prompt": "  "}),
            json!({"kind": "music", "prompt": "calm strings"}),
        ];
        let counted = Counted::of(&orders, &["clip", "image"]);
        assert_eq!((counted.pieces, counted.clips), (2, 1));
        assert_eq!(counted.kinds["image"], 1);
    }

    #[test]
    fn the_usual_amount_keeps_the_first_pieces_and_clips() {
        let orders = [
            json!({"kind": "clip", "prompt": "one"}),
            json!({"kind": "clip", "prompt": "two"}),
            json!({"kind": "image", "prompt": "three"}),
            json!({"kind": "music", "prompt": "four"}),
        ];
        let kinds = ["clip", "image", "music"];
        let prompts = |kept: Vec<&Value>| -> Vec<String> {
            kept.iter()
                .map(|order| order["prompt"].as_str().unwrap().to_owned())
                .collect()
        };
        assert_eq!(
            prompts(within(&orders, &kinds, Some((2, 1)))),
            ["one", "three"]
        );
        assert_eq!(within(&orders, &kinds, None).len(), 4);
    }

    #[test]
    fn asks_only_above_either_usual_amount_and_never_on_autopilot() {
        let usual = (4, 1);
        assert_eq!(
            decide(MediaChoice::Ask, &counted(4, 1), usual, false),
            MediaDecision::All
        );
        assert_eq!(
            decide(MediaChoice::Ask, &counted(5, 0), usual, false),
            MediaDecision::Ask
        );
        assert_eq!(
            decide(MediaChoice::Ask, &counted(3, 2), usual, false),
            MediaDecision::Ask
        );
        assert_eq!(
            decide(MediaChoice::Ask, &counted(5, 0), usual, true),
            MediaDecision::Usual { trimmed: true }
        );
        assert_eq!(
            decide(MediaChoice::All, &counted(50, 20), usual, false),
            MediaDecision::All
        );
        assert_eq!(
            decide(MediaChoice::Usual, &counted(50, 20), usual, false),
            MediaDecision::Usual { trimmed: true }
        );
    }

    #[test]
    fn a_run_waits_for_the_answer_and_follows_it() {
        use crate::{DraftSettings, RunControl, RunOptions};
        let mut store = WorkspaceStore::open(":memory:").unwrap();
        let workspace = store.create("Studio").unwrap().id;
        let draft = store
            .create_video_draft(
                workspace,
                DraftSettings {
                    title: "Harbour".into(),
                    intent: "A day at the harbour".into(),
                    profile_id: None,
                    source_ids: vec![],
                },
            )
            .unwrap();
        let run = store
            .enqueue_video_draft(workspace, draft.id, "key", &RunOptions::default())
            .unwrap();
        let mut kinds = BTreeMap::new();
        kinds.insert("clip".to_owned(), 3);
        kinds.insert("image".to_owned(), 15);
        let wanted = Counted {
            pieces: 18,
            clips: 3,
            kinds,
        };
        let ask = |store: &WorkspaceStore| {
            let claim = store.claim_generation(workspace).unwrap().unwrap();
            let asked = store.ask_about_media(
                (workspace, run.id, claim.attempt),
                "assets",
                &wanted,
                (12, 6),
            );
            assert!(is_awaiting_answer(&*asked.unwrap_err()));
            store
                .pending_media_request(workspace, run.id)
                .unwrap()
                .unwrap()
        };
        let first = ask(&store);
        assert_eq!(
            (first.pieces, first.usual_pieces, first.kinds["image"]),
            (18, 12, 15)
        );
        assert_eq!(first.title, "Harbour");
        assert_eq!(
            store
                .generation_run(workspace, run.id)
                .unwrap()
                .unwrap()
                .state,
            "paused"
        );
        assert_eq!(
            store.pending_media_requests(workspace).unwrap(),
            std::slice::from_ref(&first)
        );

        // Resuming without an answer asks again, and only the new question can be answered.
        store
            .control_generation(workspace, run.id, RunControl::Resume)
            .unwrap();
        assert!(
            store
                .pending_media_request(workspace, run.id)
                .unwrap()
                .is_none()
        );
        let second = ask(&store);
        assert_ne!(second.id, first.id);
        assert!(
            store
                .answer_media_request(workspace, run.id, first.id, MediaAnswer::All, false)
                .is_err()
        );

        store
            .answer_media_request(workspace, run.id, second.id, MediaAnswer::All, true)
            .unwrap();
        let answered = store.generation_run(workspace, run.id).unwrap().unwrap();
        assert_eq!(answered.state, "queued");
        assert_eq!(answered.snapshot["options"]["media_orders"], "all");
        let options: RunOptions =
            serde_json::from_value(answered.snapshot["options"].clone()).unwrap();
        assert_eq!(
            options.media_orders,
            Some(MediaOrders::All),
            "a re-run follows the answer"
        );
        assert_eq!(
            store.media_order_limits().unwrap().mode,
            MediaOrderMode::MakeAll,
            "stop asking makes everything from now on"
        );
        assert!(
            store
                .pending_media_request(workspace, run.id)
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .answer_media_request(workspace, run.id, second.id, MediaAnswer::Usual, false)
                .is_err(),
            "a question is answered once"
        );
    }

    #[test]
    fn the_video_s_choice_comes_before_the_setting() {
        let chosen = json!({"options": {"media_orders": "all"}});
        assert_eq!(
            MediaChoice::for_run(&chosen, MediaOrderMode::None),
            MediaChoice::All
        );
        let unset = json!({"options": {}});
        assert_eq!(
            MediaChoice::for_run(&unset, MediaOrderMode::Ask),
            MediaChoice::Ask
        );
        assert_eq!(
            MediaChoice::for_run(&unset, MediaOrderMode::MakeAll),
            MediaChoice::All
        );
        assert_eq!(
            MediaChoice::for_run(&unset, MediaOrderMode::None),
            MediaChoice::None
        );
    }
}
