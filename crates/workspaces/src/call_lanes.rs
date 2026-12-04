//! Lets agents' tool calls run side by side. A call that only reads never waits. Calls that change
//! the same item (an animation, asset, run, draft, plugin, profile or setting) take turns in the
//! order they arrived, so one change never overwrites another, and calls that let the agent design
//! an animation run a few at a time.

use std::{
    collections::HashSet,
    sync::{Condvar, LazyLock, Mutex},
};

use serde_json::{Map, Value};

/// Agent-designed animations at once: each runs an agent and a browser renderer.
const DESIGNS_AT_ONCE: usize = 3;
/// Tools that run the workspace's agent to design an animation.
const DESIGN_TOOLS: [&str; 2] = ["generate_motion_library_item", "generate_canvas_component"];

/// What a call holds while it runs: the items it changes, and whether it designs an animation.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Claim {
    items: Vec<String>,
    designs: bool,
}

impl Claim {
    /// The claim for calling `tool` with `arguments`: nothing for a call that only reads.
    pub(crate) fn of(tool: &str, arguments: &Map<String, Value>) -> Self {
        if read_only(tool) {
            return Self::default();
        }
        let workspace = arguments
            .get("workspaceId")
            .map(id_text)
            .unwrap_or_default();
        let mut items = Vec::new();
        let mut add = |kind: &str, value: &Value| match value {
            Value::Array(values) => {
                for value in values {
                    items.push(format!("{kind}:{workspace}:{}", id_text(value)));
                }
            }
            Value::Null => {}
            value => items.push(format!("{kind}:{workspace}:{}", id_text(value))),
        };
        for (field, kind) in [
            ("itemId", "motion"),
            ("basedOn", "motion"),
            ("assetId", "asset"),
            ("assetIds", "asset"),
            ("imageAssetId", "asset"),
            ("runId", "run"),
            ("draftId", "draft"),
            ("pluginId", "plugin"),
            ("pluginIds", "plugin"),
            ("settingId", "setting"),
            ("resultId", "result"),
            ("feedbackId", "feedback"),
            ("profileIds", "profile"),
        ] {
            if let Some(value) = arguments.get(field) {
                add(kind, value);
            }
        }
        // Elsewhere a profile or format only says where the work belongs.
        if tool.contains("profile") || tool.contains("format") {
            for (field, kind) in [("profileId", "profile"), ("formatId", "format")] {
                if let Some(value) = arguments.get(field) {
                    add(kind, value);
                }
            }
        }
        if items.is_empty() && tool.contains("setting") {
            items.push(format!("settings:{workspace}"));
        }
        items.sort_unstable();
        items.dedup();
        Self {
            items,
            designs: DESIGN_TOOLS.contains(&tool),
        }
    }

    /// Whether the call takes turns with others at all.
    pub(crate) fn waits(&self) -> bool {
        self.designs || !self.items.is_empty()
    }
}

fn id_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        value => value.to_string(),
    }
}

fn read_only(tool: &str) -> bool {
    static READ_ONLY: LazyLock<HashSet<String>> = LazyLock::new(|| {
        crate::operations::definitions()
            .iter()
            .filter(|tool| tool["annotations"]["readOnlyHint"] == true)
            .filter_map(|tool| tool["name"].as_str().map(str::to_owned))
            .collect()
    });
    READ_ONLY.contains(tool)
}

#[derive(Default)]
struct State {
    held: HashSet<String>,
    designing: usize,
    next_ticket: u64,
    waiting: Vec<(u64, Vec<String>, bool)>,
}

/// The turns of calls that arrive over A2A, which runs requests side by side.
pub(crate) static A2A: LazyLock<CallLanes> = LazyLock::new(CallLanes::default);

/// The turns of one server's calls.
#[derive(Default)]
pub(crate) struct CallLanes {
    state: Mutex<State>,
    changed: Condvar,
}

/// A call's turn, given back when dropped.
pub(crate) struct Turn<'a> {
    lanes: &'a CallLanes,
    claim: Claim,
}

impl CallLanes {
    /// Waits until no earlier call holds or waits for any of the claim's items, and a design slot
    /// is free when the call designs. `waiting` runs once if the call has to wait.
    pub(crate) fn take(&self, claim: Claim, waiting: impl FnOnce()) -> Turn<'_> {
        if !claim.waits() {
            return Turn { lanes: self, claim };
        }
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let ticket = state.next_ticket;
        state.next_ticket += 1;
        state
            .waiting
            .push((ticket, claim.items.clone(), claim.designs));
        let mut waiting = Some(waiting);
        loop {
            let ahead = state.waiting.iter().any(|(other, items, designs)| {
                *other < ticket
                    && (items.iter().any(|item| claim.items.contains(item))
                        || (*designs && claim.designs))
            });
            let free = claim.items.iter().all(|item| !state.held.contains(item))
                && (!claim.designs || state.designing < DESIGNS_AT_ONCE);
            if free && !ahead {
                break;
            }
            if let Some(waiting) = waiting.take() {
                drop(state);
                waiting();
                state = self
                    .state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                continue;
            }
            state = self
                .changed
                .wait(state)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
        state.waiting.retain(|(other, ..)| *other != ticket);
        state.held.extend(claim.items.iter().cloned());
        if claim.designs {
            state.designing += 1;
        }
        Turn { lanes: self, claim }
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        if !self.claim.waits() {
            return;
        }
        let mut state = self
            .lanes
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for item in &self.claim.items {
            state.held.remove(item);
        }
        if self.claim.designs {
            state.designing -= 1;
        }
        drop(state);
        self.lanes.changed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{
        sync::{Arc, mpsc},
        thread,
        time::Duration,
    };

    fn claim(tool: &str, arguments: Value) -> Claim {
        Claim::of(tool, arguments.as_object().unwrap())
    }

    #[test]
    fn claims_name_the_items_a_call_changes() {
        assert!(!claim("list_motion_library", json!({"workspaceId": 1})).waits());
        assert!(
            !claim(
                "import_workspace_asset",
                json!({"workspaceId": 1, "path": "/a.png"})
            )
            .waits()
        );
        let edit = claim(
            "generate_motion_library_item",
            json!({"workspaceId": 1, "basedOn": 4, "profileId": 2, "request": "x"}),
        );
        assert_eq!(edit.items, vec!["motion:1:4"]);
        assert!(edit.designs);
        let new = claim(
            "generate_motion_library_item",
            json!({"workspaceId": 1, "profileId": 2, "request": "x"}),
        );
        assert!(new.items.is_empty() && new.designs);
        assert_eq!(
            claim(
                "delete_workspace_assets",
                json!({"workspaceId": 1, "assetIds": [3, 2, 3]})
            )
            .items,
            vec!["asset:1:2", "asset:1:3"]
        );
        assert_eq!(
            claim("update_profile", json!({"workspaceId": 1, "profileId": 5})).items,
            vec!["profile:1:5"]
        );
    }

    #[test]
    fn changes_to_one_item_take_turns_and_others_run_at_once() {
        let lanes = Arc::new(CallLanes::default());
        let first = lanes.take(
            claim(
                "update_motion_library_item",
                json!({"workspaceId": 1, "itemId": 4}),
            ),
            || {},
        );
        let other = lanes.take(
            claim(
                "update_motion_library_item",
                json!({"workspaceId": 1, "itemId": 5}),
            ),
            || panic!("item 5 is free"),
        );
        let (sent, received) = mpsc::channel();
        let waiter = {
            let lanes = Arc::clone(&lanes);
            thread::spawn(move || {
                let notice = sent.clone();
                let _turn = lanes.take(
                    claim(
                        "update_motion_library_item",
                        json!({"workspaceId": 1, "itemId": 4}),
                    ),
                    move || notice.send("waiting").unwrap(),
                );
                sent.send("running").unwrap();
            })
        };
        assert_eq!(
            received.recv_timeout(Duration::from_secs(5)).unwrap(),
            "waiting"
        );
        assert!(received.recv_timeout(Duration::from_millis(200)).is_err());
        drop(first);
        assert_eq!(
            received.recv_timeout(Duration::from_secs(5)).unwrap(),
            "running"
        );
        waiter.join().unwrap();
        drop(other);
    }

    #[test]
    fn only_a_few_animations_are_designed_at_once() {
        let lanes = CallLanes::default();
        let design = || {
            claim(
                "generate_canvas_component",
                json!({"workspaceId": 1, "request": "x"}),
            )
        };
        let turns: Vec<_> = (0..DESIGNS_AT_ONCE)
            .map(|_| lanes.take(design(), || panic!("a slot is free")))
            .collect();
        thread::scope(|scope| {
            let (sent, received) = mpsc::channel();
            scope.spawn(|| {
                let _turn = lanes.take(design(), move || sent.send(()).unwrap());
            });
            received.recv_timeout(Duration::from_secs(5)).unwrap();
            drop(turns);
        });
    }
}
