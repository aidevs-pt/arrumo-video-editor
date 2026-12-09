//! Whole generations, run through the `arrumo-workspaces` program with a stand-in agent that
//! answers from a scenario file. They need a build whose plugins come from `tests/fixtures`:
//!
//! ```sh
//! ARRUMO_PLUGIN_REGISTRY=$PWD/crates/workspaces/tests/fixtures/registry.json \
//! ARRUMO_PLUGIN_SOURCE_ROOT=$PWD/crates/workspaces/tests/fixtures/plugins \
//!   cargo test -p arrumo-workspaces --features generation-tests --test generation
//! ```

// Test fixtures run FFmpeg on paths the test itself made.
#![allow(clippy::disallowed_methods)]

use std::{
    env,
    ffi::OsString,
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
};

use serde_json::{Value, json};

const WORKSPACE: i64 = 1;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn media_tool(variable: &str, name: &str) -> OsString {
    env::var_os(variable).unwrap_or_else(|| name.into())
}

/// One Arrumo data folder with the stand-in agent selected and its scenario set.
struct Studio {
    folder: tempfile::TempDir,
    scenario: PathBuf,
    /// What the programs this studio starts are given besides the usual, such as where the
    /// stand-in provider's certificate is.
    environment: Vec<(&'static str, OsString)>,
}

/// Lays `change` over `whole`: objects merge, anything else replaces.
fn overlay(whole: &mut Value, change: &Value) {
    match (whole, change) {
        (Value::Object(whole), Value::Object(change)) => {
            for (key, value) in change {
                overlay(whole.entry(key.clone()).or_insert(Value::Null), value);
            }
        }
        (whole, change) => *whole = change.clone(),
    }
}

impl Studio {
    fn new(scenario: &str) -> Self {
        Self::changed(scenario, &json!({}))
    }

    /// A studio whose scenario is the named one with `change` laid over it.
    fn changed(scenario: &str, change: &Value) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let source = std::fs::read(fixtures().join("scenarios").join(scenario)).unwrap();
        let mut whole: Value = serde_json::from_slice(&source).unwrap();
        overlay(&mut whole, change);
        let scenario = folder.path().join("scenario.json");
        std::fs::write(&scenario, whole.to_string()).unwrap();
        let studio = Self {
            folder,
            scenario,
            environment: Vec::new(),
        };
        let created = studio.program(&["create", "Studio"], None);
        assert!(created.status.success(), "{}", text(&created.stderr));
        let agents = studio.call("list_agent_plugins", json!({}));
        assert_eq!(
            agents["plugins"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|plugin| plugin["id"].as_str().unwrap_or_default())
                .collect::<Vec<_>>(),
            ["mock-agent", "mock-inline-agent"],
            "This build doesn't bundle the stand-in agent: build with ARRUMO_PLUGIN_REGISTRY \
             and ARRUMO_PLUGIN_SOURCE_ROOT pointing at tests/fixtures"
        );
        studio.call("set_agent_provider", json!({"pluginId": "mock-agent"}));
        studio
    }

    fn database(&self) -> PathBuf {
        self.folder.path().join("workspaces.sqlite")
    }

    /// Runs `arrumo-workspaces` on this studio's database, with the stand-in agent first on the
    /// PATH.
    fn program(&self, args: &[&str], input: Option<&str>) -> std::process::Output {
        let agent = Path::new(env!("CARGO_BIN_EXE_arrumo-mock-agent"));
        let mut path = vec![agent.parent().unwrap().to_path_buf()];
        path.extend(env::split_paths(&env::var_os("PATH").unwrap_or_default()));
        let mut child = Command::new(env!("CARGO_BIN_EXE_arrumo-workspaces"))
            .arg(self.database())
            .args(args)
            .env("PATH", env::join_paths(path).unwrap())
            .env("ARRUMO_MOCK_SCENARIO", &self.scenario)
            .env("ARRUMO_MOCK_LOG", self.folder.path().join("asked.log"))
            .env("ARRUMO_MOCK_PROMPTS", self.folder.path().join("prompts"))
            .envs(self.environment.iter().map(|(name, value)| (name, value)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        if let Some(input) = input {
            stdin.write_all(input.as_bytes()).unwrap();
        }
        drop(stdin);
        child.wait_with_output().unwrap()
    }

    /// One tool call over MCP. Returns its structured result, or the error text as `Err`.
    fn try_call(&self, tool: &str, arguments: Value) -> Result<Value, String> {
        let messages = [
            json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
                "protocolVersion": "2025-03-26", "capabilities": {},
                "clientInfo": {"name": "generation-tests", "version": "1"}}}),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": {"name": tool, "arguments": arguments}}),
        ];
        let input: String = messages
            .iter()
            .map(|message| format!("{message}\n"))
            .collect();
        let output = self.program(&["mcp"], Some(&input));
        let answer = text(&output.stdout)
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .find(|message| message["id"] == 1)
            .unwrap_or_else(|| panic!("{tool} gave no answer: {}", text(&output.stderr)));
        let result = &answer["result"];
        if result["isError"] == true || answer.get("error").is_some() {
            return Err(result["content"][0]["text"]
                .as_str()
                .map_or_else(|| answer.to_string(), str::to_owned));
        }
        Ok(result["structuredContent"].clone())
    }

    fn call(&self, tool: &str, arguments: Value) -> Value {
        self.try_call(tool, arguments)
            .unwrap_or_else(|error| panic!("{tool} failed: {error}"))
    }

    /// A few seconds of generated picture and tone, imported as footage.
    fn footage(&self, seconds: u32) -> i64 {
        self.drawn_clip(
            "clip.mp4",
            &format!("testsrc2=size=640x360:rate=30:duration={seconds}"),
            seconds,
        )
    }

    /// A queued video made from a few seconds of generated footage.
    fn queued(&self) -> i64 {
        let clip = self.footage(8);
        let draft = self.call(
            "create_video_draft",
            json!({"workspaceId": WORKSPACE, "settings": {
                "title": "Short", "intent": "A short clip about a test pattern.",
                "source_ids": [clip]}}),
        )["draft"]["id"]
            .as_i64()
            .unwrap();
        self.call(
            "enqueue_video_draft",
            json!({"workspaceId": WORKSPACE, "draftId": draft, "requestKey": "short",
                "options": {}}),
        )["run"]["id"]
            .as_i64()
            .unwrap()
    }

    /// Takes a queued video to its first cut, approving the script and the asset plan.
    fn to_first_cut(&self, run: i64) {
        self.run("process_script_stage", run);
        self.approve(run, 0);
        self.run("process_asset_plan", run);
        self.approve(run, 1);
    }

    /// A worker on the script step in its own process, returned once its agent has been asked.
    fn script_worker(&self, run: i64) -> Child {
        let agent = Path::new(env!("CARGO_BIN_EXE_arrumo-mock-agent"));
        let mut path = vec![agent.parent().unwrap().to_path_buf()];
        path.extend(env::split_paths(&env::var_os("PATH").unwrap_or_default()));
        let worker = Command::new(env!("CARGO_BIN_EXE_arrumo-workspaces"))
            .arg(self.database())
            .args(["process-script-stage", "1", &run.to_string()])
            .env("PATH", env::join_paths(path).unwrap())
            .env("ARRUMO_MOCK_SCENARIO", &self.scenario)
            .env("ARRUMO_MOCK_LOG", self.folder.path().join("asked.log"))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let started = std::time::Instant::now();
        while self.asked().is_empty() {
            assert!(
                started.elapsed().as_secs() < 60,
                "The agent was never asked"
            );
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        worker
    }

    /// The questions the stand-in agent was asked, in order.
    fn asked(&self) -> Vec<String> {
        std::fs::read_to_string(self.folder.path().join("asked.log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// Why the run failed, as the creator reads it in the run's activity.
    fn failure(&self, run: i64) -> String {
        assert_eq!(self.state(run), "failed");
        let activity = self.run("get_generation_activity", run);
        activity["events"]
            .as_array()
            .and_then(|events| events.last())
            .and_then(|event| event["detail"].as_str())
            .unwrap_or_default()
            .to_owned()
    }

    fn run(&self, tool: &str, run: i64) -> Value {
        self.call(tool, json!({"workspaceId": WORKSPACE, "runId": run}))
    }

    fn state(&self, run: i64) -> String {
        self.run("get_generation_run", run)["run"]["state"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    }

    /// Approves the result waiting for review, which must belong to `stage`.
    fn approve(&self, run: i64, stage: i64) {
        let progress = &self.run("get_production_progress", run)["progress"];
        assert_eq!(progress["stage_index"], stage, "{progress}");
        let result = progress["pending_review_id"]
            .as_i64()
            .unwrap_or_else(|| panic!("Stage {stage} isn't waiting for review: {progress}"));
        assert_eq!(self.state(run), "paused");
        self.call(
            "review_production_result",
            json!({"workspaceId": WORKSPACE, "runId": run, "resultId": result,
                "decision": "approved", "notes": ""}),
        );
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// What FFprobe reports about a file's streams and length.
fn probe(file: &Path) -> Value {
    let output = Command::new(media_tool("ARRUMO_FFPROBE", "ffprobe"))
        .args([
            "-v",
            "error",
            "-print_format",
            "json",
            "-show_streams",
            "-show_format",
        ])
        .arg(file)
        .output()
        .expect("FFprobe is needed: set ARRUMO_FFPROBE or put ffprobe on the PATH");
    assert!(output.status.success(), "{}", text(&output.stderr));
    serde_json::from_slice(&output.stdout).unwrap()
}

fn find(folder: &Path, name: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![folder.to_path_buf()];
    while let Some(folder) = pending.pop() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else if path.file_name().is_some_and(|file| file == name) {
                found.push(path);
            }
        }
    }
    found
}

#[test]
fn a_short_video_goes_from_brief_to_verified_delivery() {
    let studio = Studio::new("short.json");
    let run = studio.queued();

    // Each agent stage stops for review before the next one starts.
    studio.to_first_cut(run);
    studio.run("process_preview_edit", run);
    studio.approve(run, 2);

    // Final render, then subtitles for every format the delivery asks for, then verification.
    studio.run("process_media_stage", run);
    let subtitles = studio.folder.path().join("subtitles.srt");
    std::fs::write(
        &subtitles,
        "1\n00:00:00,000 --> 00:00:03,000\nA test pattern.\n\n\
         2\n00:00:03,000 --> 00:00:05,500\nWith a steady tone.\n",
    )
    .unwrap();
    let captured = studio.run("get_generation_run", run);
    let formats: Vec<(i64, i64, i64)> = captured["run"]["snapshot"]["formats"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| {
            let format = &entry["format"];
            let number = |key: &str| format[key].as_i64().unwrap();
            (number("id"), number("width"), number("height"))
        })
        .collect();
    assert!(!formats.is_empty());
    for (format, ..) in &formats {
        let imported = studio.call(
            "import_delivery_subtitles",
            json!({"workspaceId": WORKSPACE, "runId": run, "formatId": format,
                "source": subtitles}),
        );
        assert_eq!(imported["cues"], 2);
    }
    studio.run("process_media_stage", run);
    assert_eq!(studio.state(run), "completed");

    let video = studio.run("get_completed_video", run)["video"].clone();
    let outputs = video["delivery"]["verified_outputs"].as_array().unwrap();
    assert_eq!(outputs.len(), formats.len());
    for (format, width, height) in formats {
        let output = outputs
            .iter()
            .find(|output| output["format_id"] == format)
            .unwrap_or_else(|| panic!("No verified output for format {format}"));
        assert_eq!(output["subtitle_cues"], 2);
        let files = find(studio.folder.path(), output["video"].as_str().unwrap());
        let file = files
            .iter()
            .find(|file| file.to_string_lossy().contains("deliveries"))
            .unwrap_or_else(|| panic!("No delivered file among {files:?}"));
        let probed = probe(file);
        let stream = |kind: &str| {
            probed["streams"]
                .as_array()
                .unwrap()
                .iter()
                .find(|stream| stream["codec_type"] == kind)
                .unwrap_or_else(|| panic!("No {kind} stream in {}", file.display()))
                .clone()
        };
        let picture = stream("video");
        assert_eq!(
            (picture["width"].as_i64(), picture["height"].as_i64()),
            (Some(width), Some(height))
        );
        stream("audio");
        let seconds: f64 = probed["format"]["duration"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        assert!(
            (seconds - 6.0).abs() < 0.2,
            "The cut is 6 s, the file {seconds} s"
        );
    }
}

/// Puts the mock agent on the PATH as `arrumo-inline-agent`, the program of the plugin that gives
/// each question's schema as an argument, and selects that plugin. `install` is given the folder
/// that goes on the PATH and the mock agent's program.
fn inline_agent(studio: &mut Studio, install: impl FnOnce(&Path, &Path)) {
    let folder = studio.folder.path().join("agent-bin");
    std::fs::create_dir_all(&folder).unwrap();
    install(&folder, Path::new(env!("CARGO_BIN_EXE_arrumo-mock-agent")));
    let mut path = vec![folder];
    path.extend(env::split_paths(&env::var_os("PATH").unwrap_or_default()));
    studio
        .environment
        .push(("PATH", env::join_paths(path).unwrap()));
    studio.call(
        "set_agent_provider",
        json!({"pluginId": "mock-inline-agent"}),
    );
}

/// Some agents take a question's schema as an argument, not as a file.
#[cfg(unix)]
#[test]
fn an_agent_given_its_schema_as_an_argument_makes_the_first_cut() {
    let mut studio = Studio::new("short.json");
    inline_agent(&mut studio, |folder, mock| {
        std::os::unix::fs::symlink(mock, folder.join("arrumo-inline-agent")).unwrap();
    });
    let run = studio.queued();
    studio.to_first_cut(run);
    studio.run("process_preview_edit", run);
    assert_eq!(studio.asked(), ["sections", "placements", "cuts"]);
}

/// npm installs an agent on Windows as a command file in front of its program or its script. A
/// command file takes about 8,000 characters of arguments, and the cut's schema alone is longer.
#[cfg(windows)]
#[test]
fn an_agent_behind_npms_command_file_gets_a_schema_longer_than_a_command_file_takes() {
    for command_file in ["npm-program.cmd", "npm-script.cmd"] {
        let mut studio = Studio::new("short.json");
        inline_agent(&mut studio, |folder, mock| {
            let package = folder.join("node_modules/inline-agent/bin");
            std::fs::create_dir_all(&package).unwrap();
            std::fs::copy(mock, package.join("agent.exe")).unwrap();
            // A package whose program is a script: here the script starts the real program.
            std::fs::write(
                package.join("agent.js"),
                "#!/usr/bin/env node\n\
                 const { spawnSync } = require('node:child_process');\n\
                 const program = require('node:path').join(__dirname, 'agent.exe');\n\
                 const done = spawnSync(program, process.argv.slice(2), { stdio: 'inherit' });\n\
                 process.exit(done.status ?? 1);\n",
            )
            .unwrap();
            std::fs::copy(
                fixtures().join("command-files").join(command_file),
                folder.join("arrumo-inline-agent.cmd"),
            )
            .unwrap();
        });
        let run = studio.queued();
        studio.to_first_cut(run);
        studio.run("process_preview_edit", run);
        assert_eq!(
            studio.asked(),
            ["sections", "placements", "cuts"],
            "{command_file}"
        );
    }
}

#[test]
fn an_answer_that_breaks_its_rules_is_asked_for_once_more_then_fails_the_step() {
    // A script with no sections passes the schema's shape here and breaks the script's rules.
    let broken = json!({"needs": [], "frames": [], "questions": [], "answer": {"summary": "x"}});
    let studio = Studio::changed(
        "short.json",
        &json!({"failures": {"sections": {"raw": broken}}}),
    );
    let run = studio.queued();
    let error = studio
        .try_call(
            "process_script_stage",
            json!({"workspaceId": WORKSPACE, "runId": run}),
        )
        .unwrap_err();
    assert_eq!(
        error,
        "The script could not be written. Check the run activity for the reason"
    );
    assert_eq!(studio.failure(run), "The script could not be written.");
    assert_eq!(studio.asked(), ["sections", "sections"]);
}

#[test]
fn an_agent_that_exits_with_an_error_fails_the_step_and_keeps_what_it_printed() {
    for lines in [
        json!(["error: the model is overloaded", "try again later"]),
        json!([]),
    ] {
        let failure = json!({"failures": {"cuts": {"exit": 1, "lines": lines}}});
        let studio = Studio::changed("short.json", &failure);
        let run = studio.queued();
        studio.to_first_cut(run);
        let error = studio
            .try_call(
                "process_preview_edit",
                json!({"workspaceId": WORKSPACE, "runId": run}),
            )
            .unwrap_err();
        assert_eq!(
            error,
            "The first cut could not be made. Check the run activity for the reason"
        );
        assert_eq!(studio.failure(run), "The agent exited with an error");
        assert_eq!(studio.asked(), ["sections", "placements", "cuts", "cuts"]);

        // The agent's own words stay in its log, for the creator to read and to report.
        let logs = studio.run("list_agent_logs", run);
        let newest = &logs["logs"][0];
        assert_eq!(
            (&newest["stage"], &newest["status"]),
            (&json!("preview"), &json!("failed"))
        );
        let log = studio.call(
            "get_agent_log",
            json!({"workspaceId": WORKSPACE, "logId": newest["id"]}),
        );
        assert_eq!(log["log"]["exitCode"], 1);
        let printed: String = lines
            .as_array()
            .unwrap()
            .iter()
            .map(|line| format!("{}\n", line.as_str().unwrap()))
            .collect();
        assert_eq!(log["log"]["errors"].as_str().unwrap_or_default(), printed);
    }
}

#[test]
fn a_failed_step_runs_again_on_retry() {
    let failure = json!({"failures": {"cuts": {"exit": 1}}});
    let studio = Studio::changed("short.json", &failure);
    let run = studio.queued();
    studio.to_first_cut(run);
    let arguments = json!({"workspaceId": WORKSPACE, "runId": run});
    studio
        .try_call("process_preview_edit", arguments.clone())
        .unwrap_err();
    assert_eq!(studio.state(run), "failed");

    // The agent works again: the same run goes on from the step that failed.
    let whole = std::fs::read(fixtures().join("scenarios/short.json")).unwrap();
    std::fs::write(&studio.scenario, whole).unwrap();
    studio.call(
        "control_generation",
        json!({"workspaceId": WORKSPACE, "runId": run, "action": "retry"}),
    );
    studio.call("process_preview_edit", arguments);
    studio.approve(run, 2);
}

#[test]
fn a_cut_past_the_end_of_its_source_stops_where_the_source_ends() {
    let long = json!({"answers": {"cuts": {"cuts": [{
        "startSeconds": 0, "endSeconds": 60, "purpose": "Runs past the 8 s clip.",
        "grade": {"brightness": 0, "contrast": 100, "saturation": 100, "warmth": 0},
        "framing": {"focusX": 0.5, "focusY": 0.5}}]}}});
    let studio = Studio::changed("short.json", &long);
    let run = studio.queued();
    studio.to_first_cut(run);
    studio.run("process_preview_edit", run);
    let progress = studio.run("get_production_progress", run);
    let cut = &progress["progress"]["results"]
        .as_array()
        .and_then(|results| results.last())
        .unwrap()["result"];
    assert_eq!(cut["cuts"][0]["end_ms"], 8000, "{cut}");
    studio.approve(run, 2);
}

const SUBTITLES: &str = "1\n00:00:00,000 --> 00:00:03,000\nA test pattern.\n\n\
     2\n00:00:03,000 --> 00:00:05,500\nWith a steady tone.\n";

/// A running `arrumo-workspaces a2a` server for one studio.
struct A2aServer {
    process: Child,
    host: String,
    token: String,
}

impl A2aServer {
    fn start(studio: &Studio) -> Self {
        let token = "t".repeat(40);
        let agent = Path::new(env!("CARGO_BIN_EXE_arrumo-mock-agent"));
        let mut path = vec![agent.parent().unwrap().to_path_buf()];
        path.extend(env::split_paths(&env::var_os("PATH").unwrap_or_default()));
        let mut process = Command::new(env!("CARGO_BIN_EXE_arrumo-workspaces"))
            .arg(studio.database())
            .args(["a2a", "0"])
            .env("PATH", env::join_paths(path).unwrap())
            .env("ARRUMO_MOCK_SCENARIO", &studio.scenario)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        writeln!(process.stdin.take().unwrap(), "{token}").unwrap();
        let mut endpoint = String::new();
        BufReader::new(process.stdout.take().unwrap())
            .read_line(&mut endpoint)
            .unwrap();
        let host = endpoint
            .trim()
            .strip_prefix("http://")
            .and_then(|rest| rest.strip_suffix("/a2a"))
            .unwrap_or_else(|| panic!("Unexpected A2A endpoint {endpoint:?}"))
            .to_owned();
        Self {
            process,
            host,
            token,
        }
    }

    /// One operation sent as an A2A message. Returns the whole reply's result.
    fn send(&self, operation: &str, arguments: Value) -> Value {
        let body = json!({"jsonrpc": "2.0", "id": "1", "method": "SendMessage", "params": {
            "message": {"messageId": "generation-tests", "role": "ROLE_USER",
                "parts": [{"data": {"operation": operation, "arguments": arguments}}]}}})
        .to_string();
        let mut stream = TcpStream::connect(&self.host).unwrap();
        write!(
            stream,
            "POST /a2a HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\n\
             Content-Type: application/json\r\nA2A-Version: 1.0\r\nContent-Length: {}\r\n\
             Connection: close\r\n\r\n{body}",
            self.host,
            self.token,
            body.len()
        )
        .unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).unwrap();
        let (_, json) = reply
            .split_once("\r\n\r\n")
            .unwrap_or_else(|| panic!("{operation}: {reply}"));
        let reply: Value = serde_json::from_str(json).unwrap();
        assert!(reply.get("error").is_none(), "{operation}: {reply}");
        reply["result"].clone()
    }

    /// An operation's own result, for those that answer with a message.
    fn call(&self, operation: &str, arguments: Value) -> Value {
        self.send(operation, arguments)["message"]["parts"][0]["data"]["result"].clone()
    }
}

impl Drop for A2aServer {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// The three ways an agent or a script drives Arrumo from outside the app.
enum Transport {
    Mcp,
    A2a(A2aServer),
    CommandLine,
}

impl Studio {
    /// One command of the `arrumo-workspaces` command line, with its JSON answer.
    fn command(&self, args: &[&str]) -> Value {
        let output = self.program(args, None);
        assert!(
            output.status.success(),
            "{args:?}: {}",
            text(&output.stderr)
        );
        serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|_| panic!("{args:?} printed {}", text(&output.stdout)))
    }

    /// The short video from draft to verified delivery through one transport. Returns what the
    /// finished video holds: its state, the results of each stage and the verified outputs.
    fn deliver_through(&self, transport: &Transport) -> Value {
        let clip = self.footage(8);
        let subtitles = self.folder.path().join("subtitles.srt");
        std::fs::write(&subtitles, SUBTITLES).unwrap();
        let subtitles = subtitles.to_str().unwrap();
        let settings = json!({"title": "Short", "intent": "A short clip about a test pattern.",
            "source_ids": [clip]});
        // The shared operations take the same input over MCP and A2A.
        let operation = |name: &str, arguments: Value| match transport {
            Transport::Mcp => self.call(name, arguments),
            Transport::A2a(server) => server.call(name, arguments),
            Transport::CommandLine => unreachable!("The command line has its own commands"),
        };
        let run = match transport {
            Transport::CommandLine => {
                let draft = self.command(&["create-draft", "1", &settings.to_string()])["id"]
                    .as_i64()
                    .unwrap();
                self.command(&["enqueue-draft", "1", &draft.to_string(), "short", "{}"])["id"]
                    .as_i64()
                    .unwrap()
            }
            _ => {
                let draft = operation(
                    "create_video_draft",
                    json!({"workspaceId": WORKSPACE, "settings": settings}),
                )["draft"]["id"]
                    .as_i64()
                    .unwrap();
                let queue = json!({"workspaceId": WORKSPACE, "draftId": draft,
                    "requestKey": "short", "options": {}});
                match transport {
                    // Over A2A a queued video is a task; its run is the workspace's newest.
                    Transport::A2a(server) => {
                        server.send("enqueue_video_draft", queue);
                        operation("list_generation_runs", json!({"workspaceId": WORKSPACE}))["runs"]
                            [0]["id"]
                            .as_i64()
                            .unwrap()
                    }
                    _ => operation("enqueue_video_draft", queue)["run"]["id"]
                        .as_i64()
                        .unwrap(),
                }
            }
        };
        let id = run.to_string();
        let on_run = json!({"workspaceId": WORKSPACE, "runId": run});
        let step = |tool: &str, command: &str| match transport {
            Transport::CommandLine => self.command(&[command, "1", &id]),
            _ => operation(tool, on_run.clone()),
        };
        let approve = || {
            let waiting = match transport {
                Transport::CommandLine => self.command(&["production-progress", "1", &id]),
                _ => operation("get_production_progress", on_run.clone())["progress"].clone(),
            };
            let result = waiting["pending_review_id"].as_i64().unwrap();
            match transport {
                Transport::CommandLine => {
                    self.command(&[
                        "review-stage",
                        "1",
                        &id,
                        &result.to_string(),
                        "approved",
                        "",
                    ]);
                }
                _ => {
                    operation(
                        "review_production_result",
                        json!({"workspaceId": WORKSPACE, "runId": run, "resultId": result,
                            "decision": "approved", "notes": ""}),
                    );
                }
            }
        };
        step("process_script_stage", "process-script-stage");
        approve();
        step("process_asset_plan", "process-asset-plan");
        approve();
        step("process_preview_edit", "process-preview-edit");
        approve();
        step("process_media_stage", "process-media-stage");
        // Every transport reads the same run, so the formats come from one place.
        let captured = self.run("get_generation_run", run);
        for entry in captured["run"]["snapshot"]["formats"].as_array().unwrap() {
            let format = entry["format"]["id"].as_i64().unwrap();
            match transport {
                Transport::CommandLine => {
                    self.command(&[
                        "import-delivery-subtitles",
                        "1",
                        &id,
                        &format.to_string(),
                        subtitles,
                    ]);
                }
                _ => {
                    operation(
                        "import_delivery_subtitles",
                        json!({"workspaceId": WORKSPACE, "runId": run, "formatId": format,
                            "source": subtitles}),
                    );
                }
            }
        }
        step("process_media_stage", "process-media-stage");
        let video = match transport {
            Transport::CommandLine => self.command(&["completed-video", "1", &id]),
            _ => operation("get_completed_video", on_run.clone())["video"].clone(),
        };
        json!({
            "state": video["run"]["state"],
            "results": video["production"]["results"],
            "delivery": video["delivery"],
        })
    }
}

#[test]
fn the_same_video_ends_the_same_through_every_transport() {
    let delivered = |transport: fn(&Studio) -> Transport| {
        let studio = Studio::new("short.json");
        let transport = transport(&studio);
        studio.deliver_through(&transport)
    };
    let over_mcp = delivered(|_| Transport::Mcp);
    assert_eq!(over_mcp["state"], "completed");
    assert_eq!(over_mcp["results"].as_array().map(Vec::len), Some(5));
    assert!(
        !over_mcp["delivery"]["verified_outputs"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        delivered(|studio| Transport::A2a(A2aServer::start(studio))),
        over_mcp
    );
    assert_eq!(delivered(|_| Transport::CommandLine), over_mcp);
}

#[test]
fn a_step_whose_worker_died_is_picked_up_again_once_its_lease_lapses() {
    let studio = Studio::changed("short.json", &json!({"delays": {"sections": 20}}));
    let run = studio.queued();
    // The worker dies while its agent is writing the script.
    let mut worker = studio.script_worker(run);
    worker.kill().unwrap();
    worker.wait().unwrap();
    assert_eq!(studio.state(run), "running");

    // While the dead worker's lease lasts, nobody else takes its step.
    let whole = std::fs::read(fixtures().join("scenarios/short.json")).unwrap();
    std::fs::write(&studio.scenario, whole).unwrap();
    let arguments = json!({"workspaceId": WORKSPACE, "runId": run});
    let early = studio.call("process_script_stage", arguments.clone());
    assert_eq!(early["resultId"], Value::Null);
    assert_eq!(studio.state(run), "running");

    // A minute later the lease has lapsed. The test moves the clock by rewriting the lease.
    let database = rusqlite::Connection::open(studio.database()).unwrap();
    let lapsed = database
        .execute(
            "UPDATE generation_runs SET lease_until = unixepoch() - 1 WHERE id = ?1",
            [run],
        )
        .unwrap();
    assert_eq!(lapsed, 1);
    drop(database);
    let late = studio.call("process_script_stage", arguments);
    assert!(late["resultId"].is_i64(), "{late}");
    studio.approve(run, 0);
}

impl Studio {
    /// One of the run controls. Returns the state it left the run in, or why it was refused.
    fn control(&self, run: i64, action: &str) -> Result<String, String> {
        self.try_call(
            "control_generation",
            json!({"workspaceId": WORKSPACE, "runId": run, "action": action}),
        )
        .map(|answer| {
            answer["run"]["state"]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        })
    }
}

#[test]
fn stopping_reopens_the_step_before_for_review_and_the_later_one_is_made_again() {
    let studio = Studio::new("short.json");
    let run = studio.queued();
    studio.run("process_script_stage", run);
    studio.approve(run, 0);
    studio.run("process_asset_plan", run);

    // The asset plan waits for review; stopping goes back to the script instead.
    assert_eq!(studio.control(run, "stop").as_deref(), Ok("paused"));
    studio.approve(run, 0);
    studio.run("process_asset_plan", run);
    studio.approve(run, 1);
    assert_eq!(studio.asked(), ["sections", "placements", "placements"]);
}

#[test]
fn a_paused_run_waits_and_a_cancelled_one_is_over() {
    let studio = Studio::new("short.json");
    let run = studio.queued();
    assert_eq!(studio.control(run, "pause").as_deref(), Ok("paused"));
    assert_eq!(
        studio.run("process_script_stage", run)["resultId"],
        Value::Null
    );
    assert!(studio.asked().is_empty(), "A paused run asked its agent");

    assert_eq!(studio.control(run, "resume").as_deref(), Ok("queued"));
    studio.run("process_script_stage", run);
    assert_eq!(studio.asked(), ["sections"]);

    // A step waiting for review goes on through the review, not through resume or retry.
    let refused = "Could not change this run in its current state or workspace";
    assert_eq!(studio.control(run, "resume").unwrap_err(), refused);
    assert_eq!(studio.control(run, "retry").unwrap_err(), refused);

    assert_eq!(studio.control(run, "cancel").as_deref(), Ok("cancelled"));
    assert_eq!(studio.control(run, "retry").unwrap_err(), refused);
    assert_eq!(
        studio.run("process_script_stage", run)["resultId"],
        Value::Null
    );
    assert_eq!(studio.state(run), "cancelled");
}

#[test]
fn a_run_stopped_while_its_agent_answers_does_not_start_the_agent_again() {
    for action in ["cancel", "pause"] {
        let studio = Studio::changed("short.json", &json!({"delays": {"sections": 20}}));
        let run = studio.queued();
        let worker = studio.script_worker(run);
        let state = studio.control(run, action).unwrap();

        // The worker ends its agent within moments, long before the agent would have answered.
        let stopped = std::time::Instant::now();
        let output = worker.wait_with_output().unwrap();
        assert!(
            stopped.elapsed().as_secs() < 10,
            "{action}: the worker waited for its agent"
        );
        assert!(!output.status.success());
        assert!(
            text(&output.stderr).contains("The run was stopped while the agent worked"),
            "{action}: {}",
            text(&output.stderr)
        );
        assert_eq!(studio.asked(), ["sections"], "{action}");
        assert_eq!(studio.state(run), state, "{action}");
        let progress = studio.run("get_production_progress", run);
        assert_eq!(progress["progress"]["results"], json!([]), "{action}");
    }
}

impl Studio {
    /// A clip of one flat colour with a tone, imported under `name`.
    fn coloured_clip(&self, name: &str, colour: &str, seconds: u32) -> i64 {
        self.drawn_clip(
            name,
            &format!("color=c={colour}:size=640x360:rate=30:duration={seconds}"),
            seconds,
        )
    }

    /// A clip whose picture an FFmpeg source graph draws, with a tone, imported under `name`.
    fn drawn_clip(&self, name: &str, picture: &str, seconds: u32) -> i64 {
        let clip = self.folder.path().join(name);
        let made = Command::new(media_tool("ARRUMO_FFMPEG", "ffmpeg"))
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
            ])
            .arg(picture)
            .args(["-f", "lavfi", "-i"])
            .arg(format!("sine=frequency=440:duration={seconds}"))
            .args([
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-pix_fmt",
                "yuv420p",
            ])
            .args(["-c:a", "aac", "-shortest"])
            .arg(&clip)
            .output()
            .expect("FFmpeg is needed: set ARRUMO_FFMPEG or put ffmpeg on the PATH");
        assert!(made.status.success(), "{}", text(&made.stderr));
        self.call(
            "import_workspace_asset",
            json!({"workspaceId": WORKSPACE, "source": clip}),
        )["asset"]["id"]
            .as_i64()
            .unwrap()
    }

    /// From the first cut's turn to verified delivery. Returns each format's delivered file.
    fn delivered(&self, run: i64) -> Vec<(i64, i64, PathBuf)> {
        self.run("process_preview_edit", run);
        self.approve(run, 2);
        self.run("process_media_stage", run);
        let subtitles = self.folder.path().join("subtitles.srt");
        // Cues that fit the shortest video a scenario delivers.
        let cues =
            "1\n00:00:00,000 --> 00:00:02,000\nOne.\n\n2\n00:00:02,000 --> 00:00:04,000\nTwo.\n";
        std::fs::write(&subtitles, cues).unwrap();
        let captured = self.run("get_generation_run", run);
        let formats = captured["run"]["snapshot"]["formats"]
            .as_array()
            .unwrap()
            .clone();
        for entry in &formats {
            self.call(
                "import_delivery_subtitles",
                json!({"workspaceId": WORKSPACE, "runId": run,
                    "formatId": entry["format"]["id"], "source": subtitles}),
            );
        }
        self.run("process_media_stage", run);
        assert_eq!(self.state(run), "completed");
        let video = self.run("get_completed_video", run)["video"].clone();
        let outputs = video["delivery"]["verified_outputs"]
            .as_array()
            .unwrap()
            .clone();
        formats
            .iter()
            .map(|entry| {
                let format = &entry["format"];
                let output = outputs
                    .iter()
                    .find(|output| output["format_id"] == format["id"])
                    .unwrap_or_else(|| panic!("No verified output for {format}"));
                let file = find(self.folder.path(), output["video"].as_str().unwrap())
                    .into_iter()
                    .find(|file| file.to_string_lossy().contains("deliveries"))
                    .unwrap_or_else(|| panic!("No delivered file for {format}"));
                (
                    format["width"].as_i64().unwrap(),
                    format["height"].as_i64().unwrap(),
                    file,
                )
            })
            .collect()
    }
}

/// The colour in the middle of a video's picture at a moment, as red, green and blue.
fn colour_at(file: &Path, seconds: f64) -> [u8; 3] {
    let frame = Command::new(media_tool("ARRUMO_FFMPEG", "ffmpeg"))
        .args(["-hide_banner", "-loglevel", "error", "-ss"])
        .arg(seconds.to_string())
        .arg("-i")
        .arg(file)
        .args([
            "-frames:v",
            "1",
            "-vf",
            "crop=16:16,scale=1:1",
            "-f",
            "rawvideo",
        ])
        .args(["-pix_fmt", "rgb24", "-"])
        .output()
        .unwrap();
    assert!(frame.status.success(), "{}", text(&frame.stderr));
    frame.stdout[..3].try_into().unwrap()
}

fn seconds_of(file: &Path) -> f64 {
    probe(file)["format"]["duration"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap()
}

#[test]
fn cuts_from_two_clips_are_delivered_in_the_order_the_edit_gives() {
    let studio = Studio::new("short.json");
    let red = studio.coloured_clip("red.mp4", "red", 6);
    let blue = studio.coloured_clip("blue.mp4", "blue", 6);
    let cut = |clip: i64, start: u32, end: u32| {
        json!({"clipId": clip, "startSeconds": start, "endSeconds": end, "purpose": "A beat.",
            "grade": {"brightness": 0, "contrast": 100, "saturation": 100, "warmth": 0},
            "framing": {"focusX": 0.5, "focusY": 0.5}})
    };
    // Out of the clips' own order and back again, as a promo or a talking head is cut.
    let edit = json!({"answers": {"cuts": {"summary": "Blue, red, blue.",
        "cuts": [cut(blue, 1, 3), cut(red, 0, 2), cut(blue, 4, 5)]}}});
    let mut whole: Value =
        serde_json::from_slice(&std::fs::read(&studio.scenario).unwrap()).unwrap();
    overlay(&mut whole, &edit);
    std::fs::write(&studio.scenario, whole.to_string()).unwrap();

    let draft = studio.call(
        "create_video_draft",
        json!({"workspaceId": WORKSPACE, "settings": {"title": "Two clips",
            "intent": "Blue, then red, then blue again.", "source_ids": [red, blue]}}),
    )["draft"]["id"]
        .as_i64()
        .unwrap();
    let run = studio.call(
        "enqueue_video_draft",
        json!({"workspaceId": WORKSPACE, "draftId": draft, "requestKey": "two", "options": {}}),
    )["run"]["id"]
        .as_i64()
        .unwrap();
    studio.to_first_cut(run);
    let files = studio.delivered(run);
    assert!(
        files.len() >= 2,
        "Expected a landscape and a portrait format"
    );
    for (width, height, file) in files {
        let seconds = seconds_of(&file);
        assert!(
            (4.8..=5.3).contains(&seconds),
            "{width}x{height} lasts {seconds} s"
        );
        let is = |moment: f64, strong: usize, weak: usize| {
            let colour = colour_at(&file, moment);
            assert!(
                colour[strong] > 150 && colour[weak] < 100,
                "{width}x{height} at {moment} s is {colour:?}"
            );
        };
        is(1.0, 2, 0);
        is(3.0, 0, 2);
        is(4.5, 2, 0);
    }
}

#[test]
fn each_cut_keeps_its_own_focus_when_a_wide_clip_is_cropped_to_portrait() {
    let studio = Studio::new("short.json");
    // Red on the left half, blue on the right.
    let halves = "color=c=red:size=320x360:rate=30:duration=6[left];\
                  color=c=blue:size=320x360:rate=30:duration=6[right];[left][right]hstack";
    let clip = studio.drawn_clip("halves.mp4", halves, 6);
    let cut = |start: u32, end: u32, focus: f64| {
        json!({"clipId": clip, "startSeconds": start, "endSeconds": end, "purpose": "A side.",
            "grade": {"brightness": 0, "contrast": 100, "saturation": 100, "warmth": 0},
            "framing": {"focusX": focus, "focusY": 0.5}})
    };
    let edit = json!({"answers": {"cuts": {"summary": "Left, then right.",
        "cuts": [cut(0, 3, 0.1), cut(3, 6, 0.9)]}}});
    let mut whole: Value =
        serde_json::from_slice(&std::fs::read(&studio.scenario).unwrap()).unwrap();
    overlay(&mut whole, &edit);
    std::fs::write(&studio.scenario, whole.to_string()).unwrap();

    let draft = studio.call(
        "create_video_draft",
        json!({"workspaceId": WORKSPACE, "settings": {"title": "Sides",
            "intent": "The left side, then the right.", "source_ids": [clip]}}),
    )["draft"]["id"]
        .as_i64()
        .unwrap();
    let run = studio.call(
        "enqueue_video_draft",
        json!({"workspaceId": WORKSPACE, "draftId": draft, "requestKey": "sides", "options": {}}),
    )["run"]["id"]
        .as_i64()
        .unwrap();
    studio.to_first_cut(run);
    let files = studio.delivered(run);
    let (_, _, portrait) = files
        .iter()
        .find(|(width, height, _)| height > width)
        .expect("A portrait format");
    let left = colour_at(portrait, 1.5);
    assert!(
        left[0] > 150 && left[2] < 100,
        "The first cut shows {left:?}"
    );
    let right = colour_at(portrait, 4.5);
    assert!(
        right[2] > 150 && right[0] < 100,
        "The second cut shows {right:?}"
    );
}

impl Studio {
    /// The prompts the stand-in agent received for one kind of question, in order.
    fn prompts(&self, question: &str) -> Vec<String> {
        let mut files: Vec<PathBuf> = std::fs::read_dir(self.folder.path().join("prompts"))
            .map(|entries| entries.flatten().map(|entry| entry.path()).collect())
            .unwrap_or_default();
        files.sort();
        files
            .iter()
            .filter(|file| {
                file.file_stem()
                    .and_then(|stem| stem.to_str())
                    .is_some_and(|stem| stem.ends_with(&format!("-{question}")))
            })
            .map(|file| std::fs::read_to_string(file).unwrap())
            .collect()
    }
}

#[test]
fn the_kind_the_script_names_brings_its_guide_to_the_plan_and_the_cut() {
    let kinds = [
        "explainer",
        "data-story",
        "promo",
        "short-vertical",
        "talking-head",
        "titles",
        "animated-short",
    ];
    // Each kind's guide opens with its own heading.
    let heading = |kind: &str| {
        let guide = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("guides/{kind}.md"));
        let text = std::fs::read_to_string(&guide).unwrap();
        text.lines().next().unwrap().to_owned()
    };
    let check = |kind: &str| {
        let studio = Studio::changed(
            "short.json",
            &json!({"answers": {"sections": {"kinds": [kind]}}}),
        );
        let run = studio.queued();
        studio.to_first_cut(run);
        studio.run("process_preview_edit", run);

        // Writing the script, the agent chooses among every kind.
        let script = &studio.prompts("sections")[0];
        for offered in kinds {
            assert!(
                script.contains(&format!("- {offered}: ")),
                "{offered} isn't offered"
            );
        }
        // After that, only the chosen kind's guide goes along.
        for question in ["placements", "cuts"] {
            let prompts = studio.prompts(question);
            assert_eq!(prompts.len(), 1, "{kind}: {question}");
            for other in kinds {
                let carried = prompts[0].lines().any(|line| line == heading(other));
                assert_eq!(
                    carried,
                    other == kind,
                    "{kind}: {question} and the {other} guide"
                );
            }
        }
    };
    std::thread::scope(|scope| {
        for kind in kinds {
            scope.spawn(move || check(kind));
        }
    });
}

/// Media providers answered by a local stand-in. Linux only: there the app's own HTTPS client
/// can be told to trust a test certificate (`SSL_CERT_FILE`) and a keyring can be started just
/// for the test, so the app runs unchanged and the machine's keyring is never touched.
#[cfg(target_os = "linux")]
mod providers {
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
        path::PathBuf,
        process::{Child, Command, Stdio},
        sync::{Arc, Mutex, OnceLock},
        thread,
        time::{Duration, Instant},
    };

    use base64::Engine;
    use rustls::{ServerConfig, ServerConnection, StreamOwned, pki_types::PrivatePkcs8KeyDer};
    use serde_json::{Value, json};

    use super::{Studio, WORKSPACE, media_tool, text};

    /// The port the fixture provider's adapters name (`fixtures/plugins/mock-media`).
    const PORT: u16 = 47613;
    const HEARD: &str = "The stand-in heard a steady tone.";

    struct Request {
        path: String,
        authorization: String,
        bytes: usize,
    }

    /// An HTTPS server on this machine that answers as the fixture provider. Its adapters name
    /// one port, so every test shares one server and tells its own requests by its key.
    struct StandIn {
        certificate: PathBuf,
        seen: Arc<Mutex<Vec<Request>>>,
        _folder: tempfile::TempDir,
    }

    fn stand_in() -> &'static StandIn {
        static SHARED: OnceLock<StandIn> = OnceLock::new();
        SHARED.get_or_init(StandIn::start)
    }

    impl StandIn {
        fn start() -> Self {
            let certificate = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
            let config = Arc::new(
                ServerConfig::builder_with_provider(
                    rustls::crypto::aws_lc_rs::default_provider().into(),
                )
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(
                    vec![certificate.cert.der().clone()],
                    PrivatePkcs8KeyDer::from(certificate.signing_key.serialize_der()).into(),
                )
                .unwrap(),
            );
            let folder = tempfile::tempdir().unwrap();
            let pem = folder.path().join("stand-in.pem");
            std::fs::write(&pem, certificate.cert.pem()).unwrap();
            // A small still, as an image provider returns one.
            let still = folder.path().join("still.png");
            let drawn = Command::new(media_tool("ARRUMO_FFMPEG", "ffmpeg"))
                .args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i"])
                .args(["color=c=teal:size=1536x1024", "-frames:v", "1"])
                .arg(&still)
                .output()
                .unwrap();
            assert!(drawn.status.success(), "{}", text(&drawn.stderr));
            let still =
                base64::engine::general_purpose::STANDARD.encode(std::fs::read(still).unwrap());
            let listener = TcpListener::bind(("127.0.0.1", PORT))
                .unwrap_or_else(|error| panic!("The stand-in needs port {PORT}: {error}"));
            let seen = Arc::new(Mutex::new(Vec::new()));
            let requests = Arc::clone(&seen);
            thread::spawn(move || {
                for socket in listener.incoming().flatten() {
                    let Ok(connection) = ServerConnection::new(Arc::clone(&config)) else {
                        continue;
                    };
                    let mut stream = BufReader::new(StreamOwned::new(connection, socket));
                    // A request the app gave up on, such as one it didn't trust, is skipped.
                    if let Some(request) = read_request(&mut stream) {
                        let answer = match request.path.as_str() {
                            "/v1/transcriptions" => {
                                json!({"text": HEARD, "languages": [{"code": "en"}]})
                            }
                            "/v1/images" => json!({"data": [{"b64_json": still}]}),
                            _ => json!({"error": "The stand-in has no such address"}),
                        }
                        .to_string();
                        requests.lock().unwrap().push(request);
                        let _ = write!(
                            stream.get_mut(),
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                             Content-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                            answer.len()
                        );
                        let _ = stream.get_mut().flush();
                    }
                }
            });
            Self {
                certificate: pem,
                seen,
                _folder: folder,
            }
        }
    }

    fn read_request(stream: &mut impl BufRead) -> Option<Request> {
        let mut line = String::new();
        stream.read_line(&mut line).ok()?;
        let path = line.split_whitespace().nth(1)?.to_owned();
        let (mut authorization, mut bytes) = (String::new(), 0);
        loop {
            line.clear();
            stream.read_line(&mut line).ok()?;
            let Some((name, value)) = line.trim_end().split_once(':') else {
                break;
            };
            match name.to_ascii_lowercase().as_str() {
                "authorization" => authorization = value.trim().to_owned(),
                "content-length" => bytes = value.trim().parse().ok()?,
                _ => {}
            }
        }
        std::io::copy(&mut stream.take(bytes as u64), &mut std::io::sink()).ok()?;
        Some(Request {
            path,
            authorization,
            bytes,
        })
    }

    /// A message bus and a keyring that live only as long as the test.
    struct Keyring {
        bus: Child,
        keyring: Child,
        address: String,
        _folder: tempfile::TempDir,
    }

    impl Keyring {
        fn start() -> Self {
            let needed = "The provider tests need dbus-daemon and gnome-keyring-daemon";
            let folder = tempfile::tempdir().unwrap();
            let mut bus = Command::new("dbus-daemon")
                .args(["--session", "--nofork", "--print-address=1"])
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .expect(needed);
            let mut address = String::new();
            BufReader::new(bus.stdout.take().unwrap())
                .read_line(&mut address)
                .unwrap();
            let address = address.trim().to_owned();
            let mut keyring = Command::new("gnome-keyring-daemon")
                .args(["--foreground", "--unlock", "--components=secrets"])
                .env("DBUS_SESSION_BUS_ADDRESS", &address)
                .env("XDG_DATA_HOME", folder.path())
                .env("HOME", folder.path())
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect(needed);
            keyring.stdin.take().unwrap().write_all(b"test\n").unwrap();
            Self {
                bus,
                keyring,
                address,
                _folder: folder,
            }
        }
    }

    impl Drop for Keyring {
        fn drop(&mut self) {
            for process in [&mut self.keyring, &mut self.bus] {
                let _ = process.kill();
                let _ = process.wait();
            }
        }
    }

    /// A studio whose fixture provider has a key, as a creator would have saved it.
    struct Provided {
        studio: Studio,
        key: String,
        _keyring: Keyring,
    }

    impl Provided {
        fn new(scenario: &str, change: &Value, key: &str) -> Self {
            let keyring = Keyring::start();
            let mut studio = Studio::changed(scenario, change);
            studio.environment = vec![
                ("SSL_CERT_FILE", stand_in().certificate.clone().into()),
                ("DBUS_SESSION_BUS_ADDRESS", keyring.address.clone().into()),
            ];
            // The keyring takes a moment to start.
            let started = Instant::now();
            loop {
                let saved = studio.program(
                    &["set-plugin-credential", "mock-media", "1", "api-key"],
                    Some(key),
                );
                if saved.status.success() {
                    break;
                }
                assert!(
                    started.elapsed() < Duration::from_secs(20),
                    "The key was never saved: {}",
                    text(&saved.stderr)
                );
                thread::sleep(Duration::from_millis(250));
            }
            Self {
                studio,
                key: key.to_owned(),
                _keyring: keyring,
            }
        }

        /// The sizes of the requests this studio's key made to one of the provider's addresses.
        fn requests(&self, path: &str) -> Vec<usize> {
            let bearer = format!("Bearer {}", self.key);
            stand_in()
                .seen
                .lock()
                .unwrap()
                .iter()
                .filter(|request| request.path == path && request.authorization == bearer)
                .map(|request| request.bytes)
                .collect()
        }
    }

    #[test]
    fn footage_is_transcribed_by_the_provider_before_the_script_is_written() {
        let provided = Provided::new("short.json", &json!({}), "transcription-key");
        let studio = &provided.studio;
        let run = studio.queued();
        studio.run("process_script_stage", run);

        let requests = provided.requests("/v1/transcriptions");
        assert_eq!(requests.len(), 1, "One clip, one transcription");
        assert!(
            requests[0] > 10_000,
            "Only {} bytes of audio arrived",
            requests[0]
        );
        // The agent wrote the script with what the provider heard.
        let prompts = studio.prompts("sections");
        assert_eq!(prompts.len(), 1);
        assert!(
            prompts[0].contains(HEARD),
            "The transcript isn't in the script's prompt"
        );
        let progress = studio.run("get_production_progress", run);
        let script = &progress["progress"]["results"][0]["result"];
        assert!(script["footage_without_transcript"].is_null(), "{script}");
    }

    #[test]
    fn a_plan_above_the_usual_media_amount_orders_nothing_until_the_creator_answers() {
        let still = |number: u32| {
            json!({"kind": "image", "section": "Opening", "name": format!("Still {number}"),
                "prompt": "A teal card.", "seconds": 0, "use": "Behind the title."})
        };
        let plan = json!({"answers": {"placements": {
            "newMedia": [still(1), still(2), still(3)]}}});
        for (answer, made) in [("usual", 1), ("all", 3)] {
            let provided = Provided::new("short.json", &plan, &format!("orders-{answer}-key"));
            let studio = &provided.studio;
            let limited = studio.program(&["set-media-order-limits", "1", "1"], None);
            assert!(limited.status.success(), "{}", text(&limited.stderr));
            let run = studio.queued();
            studio.run("process_script_stage", run);
            studio.approve(run, 0);

            // Three stills where one is usual: the run stops to ask, with nothing ordered.
            assert_eq!(
                studio.run("process_asset_plan", run)["resultId"],
                Value::Null
            );
            assert_eq!(studio.state(run), "paused");
            assert!(
                provided.requests("/v1/images").is_empty(),
                "{answer}: ordered unasked"
            );
            let request = studio.run("get_media_request", run)["request"].clone();
            assert_eq!(request["stage"], "assets");
            assert_eq!(request["kinds"], json!({"image": 3}));
            assert_eq!(
                (&request["pieces"], &request["usual_pieces"]),
                (&json!(3), &json!(1))
            );

            let answered = studio.call(
                "answer_media_request",
                json!({"workspaceId": WORKSPACE, "runId": run, "requestId": request["id"],
                    "answer": answer}),
            );
            assert_eq!(answered["submitted"], true);
            assert_eq!(studio.state(run), "queued");

            // The plan the agent already made is kept: it isn't asked again, only the stills are made.
            assert!(studio.run("process_asset_plan", run)["resultId"].is_i64());
            assert_eq!(provided.requests("/v1/images").len(), made, "{answer}");
            assert_eq!(studio.asked(), ["sections", "placements"], "{answer}");
            let progress = studio.run("get_production_progress", run);
            let result = &progress["progress"]["results"][1]["result"];
            assert_eq!(
                result["asset_plan"].as_array().map(Vec::len),
                Some(made),
                "{result}"
            );
            let trimmed = result["summary"]
                .as_str()
                .unwrap_or_default()
                .contains("I kept to the usual amount of new media: 1 of the 3 pieces I wanted.");
            assert_eq!(trimmed, answer == "usual", "{result}");
        }
    }
}
