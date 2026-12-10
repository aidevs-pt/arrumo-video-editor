//! The MCP server on stdio. Each tool call runs on its own thread with its own connection, so a
//! quick call never waits behind a long one; calls that change the same item take turns (see
//! [`crate::call_lanes`]). A call that sent a progress token hears every few seconds what it is
//! doing, so a long one is never silent.

use std::io::{self, BufRead, Read, Write};
use std::path::Path;
use std::sync::{
    Mutex,
    atomic::{AtomicU8, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    WorkspaceStore,
    call_lanes::{CallLanes, Claim},
    operations,
};

const VERSION: &str = "2025-11-25";
const MAX_MESSAGE_BYTES: u64 = 128 * 1024;
/// Calls running at once; reading waits for one to finish beyond this.
const CALLS_AT_ONCE: usize = 32;
/// How often a running call with a progress token reports.
const PROGRESS_EVERY: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 10 });

#[derive(Default)]
enum Session {
    #[default]
    New,
    Initializing,
    Ready,
}

#[derive(Deserialize)]
struct ToolCall {
    name: String,
    #[serde(default)]
    arguments: serde_json::Map<String, Value>,
}

/// A tool call to run once the session reads it.
struct Pending {
    id: Value,
    call: ToolCall,
    progress: Option<Value>,
}

pub fn serve_mcp(
    store: &mut WorkspaceStore,
    database: &Path,
    mut input: impl BufRead,
    output: impl Write + Send,
) -> io::Result<()> {
    let output = Mutex::new(output);
    let lanes = CallLanes::default();
    // A database only this connection can see keeps its calls in order on it.
    let shared = database != Path::new(":memory:") && !database.as_os_str().is_empty();
    let (finished, done) = mpsc::channel::<()>();
    let mut running = 0;
    let mut session = Session::default();
    let mut line = Vec::new();
    std::thread::scope(|scope| {
        loop {
            line.clear();
            if input
                .by_ref()
                .take(MAX_MESSAGE_BYTES + 1)
                .read_until(b'\n', &mut line)?
                == 0
            {
                return Ok(());
            }
            if line.len() as u64 > MAX_MESSAGE_BYTES {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "MCP message exceeds 128 KiB",
                ));
            }
            let reply = match serde_json::from_slice(&line) {
                Ok(message) => dispatch(&mut session, message),
                Err(_) => Reply::Now(rpc_error(Value::Null, -32700, "Parse error")),
            };
            match reply {
                Reply::None => {}
                Reply::Now(response) => send(&output, &response)?,
                Reply::Call(pending) if !shared => {
                    let response = answer(store, database, &lanes, &output, pending);
                    send(&output, &response)?;
                }
                Reply::Call(pending) => {
                    while running >= CALLS_AT_ONCE {
                        let _ = done.recv();
                        running -= 1;
                    }
                    while done.try_recv().is_ok() {
                        running -= 1;
                    }
                    running += 1;
                    let (lanes, output, finished) = (&lanes, &output, finished.clone());
                    scope.spawn(move || {
                        let response = match WorkspaceStore::open(database) {
                            Ok(mut store) => answer(&mut store, database, lanes, output, pending),
                            Err(error) => {
                                crate::report_error("mcp", &error, &[]);
                                let message = crate::newer_database(&error).map_or_else(
                                    || "The workspace store is unavailable".to_owned(),
                                    ToString::to_string,
                                );
                                rpc_error(pending.id, -32603, &message)
                            }
                        };
                        let _ = send(output, &response);
                        let _ = finished.send(());
                    });
                }
            }
        }
    })
}

fn send(output: &Mutex<impl Write>, message: &Value) -> io::Result<()> {
    let mut output = output
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    serde_json::to_writer(&mut *output, message).map_err(io::Error::other)?;
    output.write_all(b"\n")?;
    output.flush()
}

enum Reply {
    None,
    Now(Value),
    Call(Pending),
}

fn dispatch(session: &mut Session, message: Value) -> Reply {
    let request_id = message.get("id");
    let id = request_id.cloned().unwrap_or(Value::Null);
    let method = message["method"].as_str();
    if message["jsonrpc"] != "2.0"
        || method.is_none()
        || request_id.is_some_and(|id| !(id.is_string() || id.is_i64() || id.is_u64()))
    {
        return Reply::Now(rpc_error(Value::Null, -32600, "Invalid request"));
    }
    let Some(method) = method else {
        return Reply::None;
    };
    if request_id.is_none() {
        if method == "notifications/initialized" && matches!(session, Session::Initializing) {
            *session = Session::Ready;
        }
        return Reply::None;
    }
    let result = match method {
        "ping" => json!({}),
        "initialize" if matches!(session, Session::New) => {
            if message["params"]["protocolVersion"].as_str().is_none()
                || !message["params"]["capabilities"].is_object()
                || !message["params"]["clientInfo"].is_object()
            {
                return Reply::Now(rpc_error(id, -32602, "Invalid initialization parameters"));
            }
            *session = Session::Initializing;
            json!({
                "protocolVersion": VERSION,
                "capabilities": {"tools": {"listChanged": false}},
                "serverInfo": {"name": crate::identity().agent_name, "version": env!("CARGO_PKG_VERSION")}
            })
        }
        "initialize" => {
            return Reply::Now(rpc_error(id, -32600, "MCP session already initialized"));
        }
        _ if !matches!(session, Session::Ready) => {
            return Reply::Now(rpc_error(id, -32002, "MCP session is not initialized"));
        }
        "tools/list" => json!({"tools": operations::definitions()}),
        "tools/call" => {
            let Some(params) = message.get("params") else {
                return Reply::Now(rpc_error(id, -32602, "Missing tool call parameters"));
            };
            let Ok(call) = ToolCall::deserialize(params) else {
                return Reply::Now(rpc_error(id, -32602, "Invalid tool call parameters"));
            };
            let progress = params["_meta"]["progressToken"].clone();
            let progress = (progress.is_string() || progress.is_number()).then_some(progress);
            return Reply::Call(Pending { id, call, progress });
        }
        _ => return Reply::Now(rpc_error(id, -32601, "Method not found")),
    };
    Reply::Now(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

/// What a running call is doing, for its progress reports.
const WAITING: u8 = 0;
const WORKING: u8 = 1;

/// Runs a tool call in its turn and returns its response, reporting progress meanwhile when the
/// client asked for it.
fn answer(
    store: &mut WorkspaceStore,
    database: &Path,
    lanes: &CallLanes,
    output: &Mutex<impl Write + Send>,
    pending: Pending,
) -> Value {
    let Pending { id, call, progress } = pending;
    let phase = AtomicU8::new(WORKING);
    let tool = call.name.clone();
    let (stop, stopped) = mpsc::channel::<()>();
    let result = std::thread::scope(|scope| {
        if let Some(token) = &progress {
            let (phase, tool) = (&phase, tool.as_str());
            scope.spawn(move || {
                let started = Instant::now();
                let mut reports = 0;
                while let Err(mpsc::RecvTimeoutError::Timeout) = stopped.recv_timeout(PROGRESS_EVERY) {
                    reports += 1;
                    let message = progress_message(tool, phase.load(Ordering::Relaxed), started.elapsed());
                    let _ = send(output, &json!({"jsonrpc": "2.0", "method": "notifications/progress",
                        "params": {"progressToken": token, "progress": reports, "message": message}}));
                }
            });
        }
        let claim = Claim::of(&call.name, &call.arguments);
        let turn = lanes.take(claim, || phase.store(WAITING, Ordering::Relaxed));
        phase.store(WORKING, Ordering::Relaxed);
        let result = call_tool(store, database, call);
        drop(turn);
        drop(stop);
        result
    });
    match result {
        Some(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
        None => rpc_error(id, -32602, "Unknown tool"),
    }
}

fn progress_message(tool: &str, phase: u8, elapsed: Duration) -> String {
    let seconds = elapsed.as_secs();
    let elapsed = match seconds {
        0..60 => format!("{seconds} s"),
        _ => format!("{} min {} s", seconds / 60, seconds % 60),
    };
    if phase == WAITING {
        return format!("Waiting {elapsed} for another change to the same item to finish");
    }
    let doing = match tool {
        "generate_motion_library_item" | "generate_canvas_component" => {
            "The agent is designing and rendering the animation; read its log with list_agent_logs"
        }
        tool if tool.starts_with("render") || tool.contains("render") => "Rendering",
        tool if tool.starts_with("generate") => "Generating",
        tool if tool.starts_with("wait") => "Waiting for the run",
        _ => "Working",
    };
    format!("{doing} ({elapsed})")
}

fn call_tool(store: &mut WorkspaceStore, database: &Path, call: ToolCall) -> Option<Value> {
    Some(
        match operations::invoke(store, database, &call.name, call.arguments)? {
            Ok(data) => json!({
                "content": [{"type": "text", "text": data.to_string()}],
                "structuredContent": data
            }),
            Err(error) => tool_error(&error),
        },
    )
}

fn tool_error(message: &str) -> Value {
    json!({"isError": true, "content": [{"type": "text", "text": message}]})
}

fn rpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn negotiates_stdio_session_and_only_replies_to_requests() {
        let mut store = WorkspaceStore::open(":memory:").unwrap();
        store.create("Studio").unwrap();
        let requests = r#"
{"jsonrpc":"2.0","id":1,"method":"tools/list"}
{"jsonrpc":"2.0","id":2,"method":"initialize","params":{"protocolVersion":"2025-11-25","clientInfo":{"name":"fixture","version":"1"},"capabilities":{}}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
{"jsonrpc":"2.0","id":"list","method":"tools/list"}
{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"list_workspaces"}}
{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"list_plugin_actions","arguments":{"unexpected":true}}}
"#;
        let mut output = Vec::new();
        serve_mcp(
            &mut store,
            Path::new(":memory:"),
            requests.trim_start().as_bytes(),
            &mut output,
        )
        .unwrap();
        let responses: Vec<Value> = std::str::from_utf8(&output)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(responses.len(), 5);
        assert_eq!(responses[0]["error"]["code"], -32002);
        assert_eq!(responses[1]["result"]["protocolVersion"], VERSION);
        assert_eq!(responses[2]["id"], "list");
        assert_eq!(
            responses[2]["result"]["tools"].as_array().unwrap().len(),
            200
        );
        assert_eq!(
            responses[3]["result"]["structuredContent"]["workspaces"][0]["name"],
            "Studio"
        );
        assert_eq!(responses[4]["result"]["isError"], true);
    }

    #[test]
    fn a_call_on_data_from_a_newer_version_says_so() {
        let temp = tempfile::tempdir().unwrap();
        let database = temp.path().join("studio.sqlite");
        let mut store = WorkspaceStore::open(&database).unwrap();
        let version: i64 = rusqlite::Connection::open(&database)
            .unwrap()
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        rusqlite::Connection::open(&database)
            .unwrap()
            .pragma_update(None, "user_version", version + 1)
            .unwrap();
        let requests = r#"
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","clientInfo":{"name":"fixture","version":"1"},"capabilities":{}}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"list_workspaces"}}
"#;
        let mut output = Vec::new();
        serve_mcp(
            &mut store,
            &database,
            requests.trim_start().as_bytes(),
            &mut output,
        )
        .unwrap();
        let responses: Vec<Value> = std::str::from_utf8(&output)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert!(
            responses[1]["error"]["message"]
                .as_str()
                .unwrap()
                .contains("newer version of Arrumo")
        );
    }

    #[test]
    #[cfg_attr(core_only, ignore = "needs the bundled default plugins")]
    fn generation_failures_tell_the_agent_why() {
        let temp = tempfile::tempdir().unwrap();
        let database = temp.path().join("studio.sqlite");
        let mut store = WorkspaceStore::open(&database).unwrap();
        let workspace = store.create("Studio").unwrap().id;
        let call = |store: &mut WorkspaceStore, name: &str, arguments: Value| {
            call_tool(
                store,
                &database,
                ToolCall {
                    name: name.into(),
                    arguments: arguments.as_object().unwrap().clone(),
                },
            )
            .unwrap()
        };
        let model_alone = call(
            &mut store,
            "generate_library_video",
            json!({"workspaceId": workspace, "prompt": "Waves", "aspectRatio": "16:9", "model": "seedance-2.0"}),
        );
        assert_eq!(model_alone["isError"], true);
        assert!(
            model_alone["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("Name the provider whose model you want")
        );
        let foreign = call(
            &mut store,
            "generate_library_images",
            json!({"workspaceId": workspace, "prompt": "Desk", "aspectRatio": "16:9", "count": 1, "references": [999]}),
        );
        assert!(
            foreign["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("not in this workspace")
        );
    }

    #[test]
    fn waiting_returns_when_the_run_needs_the_agent() {
        let temp = tempfile::tempdir().unwrap();
        let database = temp.path().join("studio.sqlite");
        let mut store = WorkspaceStore::open(&database).unwrap();
        let workspace = store.create("Studio").unwrap().id;
        let draft = store
            .create_video_draft(
                workspace,
                crate::DraftSettings {
                    title: "Launch".into(),
                    intent: "Demo".into(),
                    profile_id: None,
                    source_ids: vec![],
                },
            )
            .unwrap();
        let mut call = |name: &str, arguments: Value| {
            call_tool(
                &mut store,
                &database,
                ToolCall {
                    name: name.into(),
                    arguments: arguments.as_object().unwrap().clone(),
                },
            )
            .unwrap()["structuredContent"]
                .clone()
        };
        let queued = call(
            "enqueue_video_draft",
            json!({"workspaceId": workspace, "draftId": draft.id, "requestKey": "launch"}),
        );
        assert!(queued["next"].as_str().unwrap().contains("wait_for_run"));
        let run = queued["run"]["id"].as_i64().unwrap();
        let still = call(
            "wait_for_run",
            json!({"workspaceId": workspace, "runId": run, "timeoutSeconds": 1}),
        );
        assert_eq!(still["waiting"], true);
        call(
            "control_generation",
            json!({"workspaceId": workspace, "runId": run, "action": "pause"}),
        );
        let started = std::time::Instant::now();
        let paused = call(
            "wait_for_run",
            json!({"workspaceId": workspace, "runId": run, "timeoutSeconds": 30}),
        );
        assert_eq!(paused["waiting"], false);
        assert!(paused["next"].as_str().unwrap().contains("paused"));
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }

    #[test]
    fn refused_feedback_says_what_to_fix() {
        let temp = tempfile::tempdir().unwrap();
        let database = temp.path().join("studio.sqlite");
        let mut store = WorkspaceStore::open(&database).unwrap();
        let workspace = store.create("Studio").unwrap().id;
        let mut say = |arguments: Value| {
            let answer = call_tool(
                &mut store,
                &database,
                ToolCall {
                    name: "add_workspace_feedback".into(),
                    arguments: arguments.as_object().unwrap().clone(),
                },
            )
            .unwrap();
            answer["content"][0]["text"].as_str().unwrap().to_owned()
        };
        assert!(
            say(json!({"workspaceId": workspace, "title": "Pacing", "content": "Cut silences"}))
                .ends_with("`markdown` is missing")
        );
        assert!(
            say(
                json!({"workspaceId": workspace, "title": "Pacing", "markdown": "Cut", "tags": []})
            )
            .contains("`tags` is not an argument of this tool")
        );
        assert_eq!(
            say(json!({"workspaceId": workspace, "title": "  ", "markdown": "Cut silences"})),
            "The feedback title can't be blank"
        );
        assert_eq!(
            say(json!({"workspaceId": 999, "title": "Pacing", "markdown": "Cut silences"})),
            "No workspace has that workspaceId"
        );
        assert!(
            say(json!({"workspaceId": workspace, "title": "Pacing", "markdown": "Cut silences"}))
                .contains("\"title\":\"Pacing\"")
        );
    }

    #[test]
    fn imports_context_suggestions_like_the_desktop() {
        let temp = tempfile::tempdir().unwrap();
        let database = temp.path().join("studio.sqlite");
        let mut store = WorkspaceStore::open(&database).unwrap();
        let workspace = store.create("Studio").unwrap().id;
        let call = |store: &mut WorkspaceStore, arguments: Value| {
            call_tool(
                store,
                &database,
                ToolCall {
                    name: "import_workspace_context".into(),
                    arguments: arguments.as_object().unwrap().clone(),
                },
            )
            .unwrap()
        };
        let result = call(
            &mut store,
            json!({"workspaceId": workspace, "colors": ["#ffcc00"],
                "profiles": [{"name": "Speedruns", "description": "Fast solves", "guidance": "", "color": null}]}),
        );
        assert_eq!(result["structuredContent"]["colors"], 1);
        assert_eq!(result["structuredContent"]["profiles"], 1);
        assert_eq!(store.brand_colors(workspace).unwrap(), vec!["#FFCC00"]);
        let rejected = call(&mut store, json!({"workspaceId": workspace, "extra": true}));
        assert_eq!(rejected["isError"], true);
    }

    #[test]
    fn a_long_call_neither_blocks_a_quick_one_nor_stays_silent() {
        let temp = tempfile::tempdir().unwrap();
        let database = temp.path().join("studio.sqlite");
        let mut store = WorkspaceStore::open(&database).unwrap();
        let workspace = store.create("Studio").unwrap().id;
        let draft = store
            .create_video_draft(
                workspace,
                crate::DraftSettings {
                    title: "Launch".into(),
                    intent: "Demo".into(),
                    profile_id: None,
                    source_ids: vec![],
                },
            )
            .unwrap();
        let queued = call_tool(
            &mut store,
            &database,
            ToolCall {
                name: "enqueue_video_draft".into(),
                arguments:
                    json!({"workspaceId": workspace, "draftId": draft.id, "requestKey": "launch"})
                        .as_object()
                        .unwrap()
                        .clone(),
            },
        )
        .unwrap();
        let run = queued["structuredContent"]["run"]["id"].as_i64().unwrap();
        let requests = format!(
            r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{"protocolVersion":"2025-11-25","clientInfo":{{"name":"fixture","version":"1"}},"capabilities":{{}}}}}}
{{"jsonrpc":"2.0","method":"notifications/initialized"}}
{{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{{"name":"wait_for_run","arguments":{{"workspaceId":{workspace},"runId":{run},"timeoutSeconds":3}},"_meta":{{"progressToken":"wait"}}}}}}
{{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{{"name":"list_workspaces"}}}}
"#
        );
        let started = std::time::Instant::now();
        let mut output = Vec::new();
        serve_mcp(&mut store, &database, requests.as_bytes(), &mut output).unwrap();
        let messages: Vec<Value> = std::str::from_utf8(&output)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let position = |id: i64| {
            messages
                .iter()
                .position(|message| message["id"] == id)
                .unwrap()
        };
        assert!(position(3) < position(2), "{messages:#?}");
        assert_eq!(
            messages[position(2)]["result"]["structuredContent"]["waiting"],
            true
        );
        let progress: Vec<&Value> = messages
            .iter()
            .filter(|message| message["method"] == "notifications/progress")
            .collect();
        assert!(
            !progress.is_empty()
                && progress
                    .iter()
                    .all(|message| message["params"]["progressToken"] == "wait")
        );
        assert!(
            progress[0]["params"]["message"]
                .as_str()
                .unwrap()
                .starts_with("Waiting for the run")
        );
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
    }

    #[test]
    fn a_frame_strip_into_a_missing_folder_says_so() {
        let temp = tempfile::tempdir().unwrap();
        let database = temp.path().join("studio.sqlite");
        let mut store = WorkspaceStore::open(&database).unwrap();
        let workspace = store.create("Studio").unwrap().id;
        let destination = temp.path().join("not-yet").join("strip.png");
        let answer = call_tool(
            &mut store,
            &database,
            ToolCall {
                name: "render_frame_strip".into(),
                arguments: json!({"workspaceId": workspace, "assetId": 1, "start": 0, "end": 2,
                                  "frames": 4, "destination": destination})
                .as_object()
                .unwrap()
                .clone(),
            },
        )
        .unwrap();
        assert_eq!(answer["isError"], true);
        assert!(
            answer["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("folder does not exist")
        );
    }

    #[test]
    fn rejects_overlong_stdio_messages_before_parsing() {
        let mut store = WorkspaceStore::open(":memory:").unwrap();
        let input = vec![b' '; MAX_MESSAGE_BYTES as usize + 1];
        let mut output = Vec::new();
        assert!(
            serve_mcp(
                &mut store,
                Path::new(":memory:"),
                input.as_slice(),
                &mut output
            )
            .is_err()
        );
        assert!(output.is_empty());
    }

    #[test]
    fn a_plugins_files_are_read_and_cleared_the_same_over_mcp_a2a_and_the_library() {
        let temp = tempfile::tempdir().unwrap();
        let database = temp.path().join("studio.sqlite");
        let mut store = WorkspaceStore::open(&database).unwrap();
        store
            .install_plugin_manifest(
                br#"{"schemaVersion": 1, "id": "fixture-kept", "name": "Fixture",
                     "description": "Fixture", "capabilities": {"transcription":
                     {"name": "Transcription", "description": "Fixture"}}}"#,
            )
            .unwrap();
        let app = temp
            .path()
            .join("studio.sqlite.plugin-files/plugin-fixture-kept/app");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(app.join("note.txt"), "hello").unwrap();
        let arguments = json!({"pluginId": "fixture-kept"});
        let over_mcp = |store: &mut WorkspaceStore, name: &str, arguments: &Value| {
            let answer = call_tool(
                store,
                &database,
                ToolCall {
                    name: name.into(),
                    arguments: arguments.as_object().unwrap().clone(),
                },
            )
            .unwrap();
            let text = answer["content"][0]["text"].as_str().unwrap().to_owned();
            (answer["isError"] == true, text)
        };
        let over_a2a = |store: &mut WorkspaceStore, name: &str| {
            let request = json!({"jsonrpc": "2.0", "id": "q", "method": "SendMessage", "params":
                {"message": {"messageId": "m", "role": "ROLE_USER",
                             "parts": [{"data": {"operation": name, "arguments": arguments}}]}}});
            let answer = crate::a2a::dispatch(
                store,
                &database,
                Some("1.0"),
                request.to_string().as_bytes(),
            );
            answer["result"]["message"]["parts"][0]["data"]["result"].clone()
        };
        let held = json!({"pluginId": "fixture-kept", "bytes": 5, "entries": 1});
        let (_, read) = over_mcp(&mut store, "get_plugin_files", &arguments);
        assert_eq!(serde_json::from_str::<Value>(&read).unwrap(), held);
        assert_eq!(over_a2a(&mut store, "get_plugin_files"), held);
        let direct = store.plugin_files("fixture-kept").unwrap();
        assert_eq!((direct.bytes, direct.entries), (5, 1));
        let none = json!({"pluginId": "fixture-kept", "bytes": 0, "entries": 0});
        assert_eq!(over_a2a(&mut store, "clear_plugin_files"), none);
        assert!(app.is_dir() && !app.join("note.txt").exists());
        std::fs::write(app.join("again.txt"), "hello").unwrap();
        let (_, cleared) = over_mcp(&mut store, "clear_plugin_files", &arguments);
        assert_eq!(serde_json::from_str::<Value>(&cleared).unwrap(), none);
        let (refused, why) = over_mcp(
            &mut store,
            "get_plugin_files",
            &json!({"pluginId": "missing"}),
        );
        assert!(refused, "{why}");
        assert!(
            why.contains(crate::plugin_activation::NOT_INSTALLED),
            "{why}"
        );
    }

    #[test]
    fn media_questions_get_the_same_answer_over_mcp_a2a_and_the_library() {
        let temp = tempfile::tempdir().unwrap();
        let tone = temp.path().join("tone.wav");
        let made = crate::quiet_command(crate::media_tools::ffmpeg())
            .args(["-v", "error", "-f", "lavfi", "-i"])
            .arg("aevalsrc='0.3*sin(2*PI*440*t)*(lt(t,1)+gte(t,2))':s=48000:d=3")
            .arg(&tone)
            .status()
            .is_ok_and(|status| status.success());
        if !made {
            eprintln!("FFmpeg is unavailable; skipping the media question check");
            return;
        }
        let database = temp.path().join("studio.sqlite");
        let mut store = WorkspaceStore::open(&database).unwrap();
        let workspace = store.create("Studio").unwrap().id;
        let asset = store
            .import_asset(&crate::asset_root(&database), workspace, &tone)
            .unwrap()
            .id;
        let arguments = json!({"workspaceId": workspace, "assetId": asset, "about": "pauses",
                               "start": 0, "end": 3});
        let over_mcp = call_tool(
            &mut store,
            &database,
            ToolCall {
                name: "analyze_media".into(),
                arguments: arguments.as_object().unwrap().clone(),
            },
        )
        .unwrap();
        let over_mcp: Value =
            serde_json::from_str(over_mcp["content"][0]["text"].as_str().unwrap()).unwrap();
        let request = json!({"jsonrpc": "2.0", "id": "q", "method": "SendMessage", "params":
            {"message": {"messageId": "m", "role": "ROLE_USER",
                         "parts": [{"data": {"operation": "analyze_media", "arguments": arguments}}]}}});
        let over_a2a = crate::a2a::dispatch(
            &mut store,
            &database,
            Some("1.0"),
            request.to_string().as_bytes(),
        );
        let over_a2a = &over_a2a["result"]["message"]["parts"][0]["data"]["result"];
        let direct = store
            .analyze_media(
                &database,
                workspace,
                crate::FrameStripSource::Asset(asset),
                "pauses",
                (0.0, 3.0),
            )
            .unwrap();
        assert_eq!(over_mcp, direct);
        assert_eq!(over_a2a, &direct);
        let pause = &direct["answer"]["pauses"][0];
        assert!(
            (pause["start"].as_f64().unwrap() - 1.0).abs() < 0.05,
            "{direct}"
        );
        // A question about something else is refused with what may be asked.
        let mut wrong = arguments.as_object().unwrap().clone();
        wrong.insert("about".into(), json!("faces"));
        let refused = call_tool(
            &mut store,
            &database,
            ToolCall {
                name: "analyze_media".into(),
                arguments: wrong,
            },
        )
        .unwrap();
        assert_eq!(refused["isError"], true, "{refused}");
    }
}
