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
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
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
        let studio = Self { folder, scenario };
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
            ["mock-agent"],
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
        let clip = self.folder.path().join("clip.mp4");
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
            .arg(format!("testsrc2=size=640x360:rate=30:duration={seconds}"))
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
