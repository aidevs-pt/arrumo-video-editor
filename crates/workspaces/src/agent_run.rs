//! Runs an agent provider's declared structured run: one non-interactive CLI call that answers a
//! prompt with JSON following a schema. Provider flags come from the plugin manifest.

use crate::Launch;
use std::{
    collections::BTreeMap,
    error::Error,
    fmt, fs,
    io::{self, Read, Write},
    process::Stdio,
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};

use serde_json::Value;

use crate::{
    AgentPlugin,
    agent_cli::find_agent_cli,
    plugin_catalog::{CreatorReason, StructuredRun, StructuredSource},
    poisoned,
};

/// How an agent that exited with an error is described.
pub(crate) const EXITED: &str = "The agent exited with an error";
const MAX_ANSWER_BYTES: u64 = 4 * 1024 * 1024;
/// How much of each output stream a saved log keeps.
pub(crate) const MAX_LOG_BYTES: usize = 256 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum AgentRunError {
    /// The provider does not declare structured runs.
    Unsupported,
    /// The provider's CLI is not installed or not on the PATH.
    Unavailable,
    TimedOut,
    /// The run was stopped while the agent worked, so nothing is tried in its place.
    Stopped,
    /// The agent exited with an error, reported failure, or returned something unreadable.
    Failed(&'static str),
    /// Arrumo could not prepare the run or read its answer, for the reason the cause gives.
    Broke(&'static str, RunCause),
    /// The agent exited with an error; the cause holds the error lines it printed.
    Exited(RunCause),
    /// The agent said why it stopped, and the creator can fix it, such as by signing in. Shown
    /// to the creator, never reported.
    NeedsCreator(CreatorReason),
}

/// What made an agent run break, kept for crash reports. Runs compare equal whatever the cause.
#[derive(Debug)]
pub struct RunCause(Box<dyn Error + Send + Sync>);

impl PartialEq for RunCause {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl Eq for RunCause {}

/// For `map_err`: the run broke for `reason`, because of the error.
pub(crate) fn broke<E: Into<Box<dyn Error + Send + Sync>>>(
    reason: &'static str,
) -> impl FnOnce(E) -> AgentRunError {
    move |cause| AgentRunError::Broke(reason, RunCause(cause.into()))
}

impl fmt::Display for AgentRunError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Unsupported => "The selected agent cannot run production stages",
            Self::Unavailable => "The selected agent's command line tool was not found",
            Self::TimedOut => "The agent did not answer in time",
            Self::Stopped => "The run was stopped while the agent worked",
            Self::Failed(reason) | Self::Broke(reason, _) => reason,
            Self::Exited(_) => EXITED,
            Self::NeedsCreator(CreatorReason::SignedOut) => {
                "The agent isn't signed in. Sign in to it, then retry"
            }
            Self::NeedsCreator(CreatorReason::UsageLimit) => {
                "The agent reached its usage limit. Retry once it resets"
            }
            Self::NeedsCreator(CreatorReason::Offline) => {
                "The agent couldn't reach its service. Check the connection, then retry"
            }
        })
    }
}

impl Error for AgentRunError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Broke(_, cause) | Self::Exited(cause) => Some(&*cause.0 as _),
            _ => None,
        }
    }
}

/// What one agent run was asked and printed, readable while it is still running.
#[derive(Default)]
pub(crate) struct AgentTranscript {
    pub command: Mutex<String>,
    pub output: Mutex<Vec<u8>>,
    pub errors: Mutex<Vec<u8>>,
    pub exit_code: Mutex<Option<i32>>,
}

impl AgentTranscript {
    pub(crate) fn output_text(&self) -> String {
        tail_text(
            &self
                .output
                .lock()
                .map(|bytes| bytes.clone())
                .unwrap_or_default(),
        )
    }

    pub(crate) fn errors_text(&self) -> String {
        tail_text(
            &self
                .errors
                .lock()
                .map(|bytes| bytes.clone())
                .unwrap_or_default(),
        )
    }
}

/// Keeps the end of long output, where failures are reported.
fn tail_text(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    if text.len() <= MAX_LOG_BYTES {
        return text.into_owned();
    }
    let mut start = text.len() - MAX_LOG_BYTES;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    format!("…\n{}", &text[start..])
}

fn capture(mut stream: impl Read, sink: &Mutex<Vec<u8>>, limit: u64) -> io::Result<()> {
    let mut buffer = [0; 8192];
    loop {
        let read = stream.read(&mut buffer)?;
        if read == 0 {
            return Ok(());
        }
        let mut sink = sink.lock().map_err(poisoned("poisoned"))?;
        if (sink.len() as u64) < limit {
            sink.extend_from_slice(&buffer[..read]);
        }
    }
}

/// Whether an agent run may be continued with a follow-up message.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum AgentSession {
    /// A one-off run that leaves no session behind.
    #[default]
    Ephemeral,
    /// A first run whose session is kept for a follow-up.
    Keep,
    /// A follow-up in this session; `keep` keeps it for another one.
    Continue { id: String, keep: bool },
}

/// Whether the plugin can continue a session with a follow-up message.
pub(crate) fn resumes_sessions(plugin: &AgentPlugin) -> bool {
    plugin
        .cli
        .structured_run
        .as_ref()
        .is_some_and(|run| run.resume.is_some())
}

/// Runs the agent once, recording what it prints in `transcript`, and keeping or continuing its
/// session as `session` says. `tick` is called about every second while it works, so callers can
/// renew leases, save progress, or stop early by returning an error. After a run that keeps its session, `session` becomes `Continue` with the session ID the
/// agent reported, or `Ephemeral` when it reported none.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_structured_session(
    plugin: &AgentPlugin,
    prompt: &str,
    schema: &Value,
    timeout: Duration,
    settings: &BTreeMap<String, Value>,
    images: &[std::path::PathBuf],
    work_folder: Option<&std::path::Path>,
    transcript: &AgentTranscript,
    session: &mut AgentSession,
    tick: impl FnMut() -> Result<(), Box<dyn Error>>,
) -> Result<Value, AgentRunError> {
    let run = plugin
        .cli
        .structured_run
        .as_ref()
        .ok_or(AgentRunError::Unsupported)?;
    let (template, keep, resumed) = match &*session {
        AgentSession::Ephemeral => (&run.args, false, None),
        AgentSession::Keep => (&run.args, run.resume.is_some(), None),
        AgentSession::Continue { id, keep } => (
            &run.resume.as_ref().ok_or(AgentRunError::Unsupported)?.args,
            *keep,
            Some(id.clone()),
        ),
    };
    let executable = find_agent_cli(plugin).ok_or(AgentRunError::Unavailable)?;
    let failed = |reason| AgentRunError::Failed(reason);
    let directory = tempfile::tempdir().map_err(broke("Could not prepare the agent run"))?;
    let (schema, checked_lists) =
        crate::inline_schema::unmarked(without_repeated_choices(schema.clone()));
    let schema_text = schema.to_string();
    let schema_path = directory.path().join("schema.json");
    let output_path = directory.path().join("answer.json");
    fs::write(&schema_path, &schema_text).map_err(broke("Could not prepare the agent run"))?;
    let places = Placeholders {
        template,
        keep,
        session: resumed.as_deref(),
    };
    let expand = |schema: &str| {
        expand_args(
            run,
            &places,
            settings,
            images,
            schema,
            &schema_path,
            &output_path,
        )
    };
    let later: &[String] = match (&run.image_input, images.is_empty()) {
        (Some(input), false) => &input.args,
        _ => &[],
    };
    let inline = template.iter().filter(|arg| *arg == "{schema}").count();
    let mut args = if inline == 0 {
        expand(&schema_text)
    } else {
        args_with_schema(expand, later, inline, &schema, &checked_lists)
            .ok_or(failed(crate::inline_schema::TOO_LONG))?
    };
    let stdin = match (&run.image_input, images.is_empty()) {
        (Some(input), false) => {
            args.extend(input.args.iter().map(std::ffi::OsString::from));
            image_stdin(input, prompt, images).map_err(|error| {
                broke("Could not attach the images for the agent")(crate::copied(error))
            })?
        }
        _ => prompt.to_owned(),
    };
    let start = crate::command_files::start(executable, &args).map_err(failed)?;
    if let Ok(mut command) = transcript.command.lock() {
        // Image paths are local; the log only says how many were attached.
        *command = describe_command(&start, &declared_args(run, &places, settings, &[]));
        if !images.is_empty() {
            command.push_str(&format!(" (+{} images)", images.len().min(MAX_IMAGES)));
        }
    }

    let args = start.with(args);
    if let Err(error) = run_agent_process(
        start.program,
        args,
        work_folder.unwrap_or(directory.path()),
        &stdin,
        timeout,
        transcript,
        tick,
    ) {
        return Err(with_declared_failure(run, error, transcript));
    }
    let document = match run.result.source {
        StructuredSource::Stdout => transcript
            .output
            .lock()
            .map(|bytes| bytes.clone())
            .map_err(crate::refused(failed("Could not read the agent's answer")))?,
        StructuredSource::StdoutLastLine => transcript
            .output
            .lock()
            .map(|bytes| last_line(&bytes).to_vec())
            .map_err(crate::refused(failed("Could not read the agent's answer")))?,
        StructuredSource::OutputFile => {
            let file = fs::File::open(&output_path).map_err(broke("The agent wrote no answer"))?;
            let mut buffer = Vec::new();
            file.take(MAX_ANSWER_BYTES + 1)
                .read_to_end(&mut buffer)
                .map_err(broke("Could not read the agent's answer"))?;
            buffer
        }
    };
    if document.len() as u64 > MAX_ANSWER_BYTES {
        return Err(failed("The agent's answer is too large"));
    }
    let answer = extract_answer(run, &document)?;
    *session =
        match (&run.resume, keep) {
            (Some(resume), true) => reported_session(resume, transcript).or(resumed).map_or(
                AgentSession::Ephemeral,
                |id| AgentSession::Continue { id, keep: true },
            ),
            _ => AgentSession::Ephemeral,
        };
    Ok(answer)
}

/// The session ID the agent printed, found with the plugin's declared pattern or pointer.
pub(crate) fn reported_session(
    resume: &crate::plugin_catalog::ResumeRun,
    transcript: &AgentTranscript,
) -> Option<String> {
    let stream = match resume.session.stream {
        crate::plugin_catalog::SessionStream::Stdout => &transcript.output,
        crate::plugin_catalog::SessionStream::Stderr => &transcript.errors,
    };
    let bytes = stream.lock().ok()?.clone();
    let text = String::from_utf8_lossy(&bytes);
    let pattern = resume
        .session
        .pattern
        .as_deref()
        .and_then(|pattern| regex::Regex::new(pattern).ok());
    text.lines().find_map(|line| {
        let candidate = match (&resume.session.pointer, &pattern) {
            (Some(pointer), _) => serde_json::from_str::<Value>(line.trim())
                .ok()?
                .pointer(pointer)?
                .as_str()?
                .to_owned(),
            (None, Some(pattern)) => pattern.captures(line)?.get(1)?.as_str().to_owned(),
            (None, None) => return None,
        };
        (!candidate.is_empty()
            && candidate.len() <= 128
            && candidate
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte)))
        .then_some(candidate)
    })
}

/// Which declared arguments a run uses and what fills its session placeholders.
struct Placeholders<'a> {
    template: &'a [String],
    keep: bool,
    session: Option<&'a str>,
}

/// Starts the agent with `args`, writes the prompt to its stdin and waits for it to exit,
/// recording its output in `transcript` and calling `tick` about every second.
pub(crate) fn run_agent_process(
    executable: std::path::PathBuf,
    args: Vec<std::ffi::OsString>,
    directory: &std::path::Path,
    prompt: &str,
    timeout: Duration,
    transcript: &AgentTranscript,
    mut tick: impl FnMut() -> Result<(), Box<dyn Error>>,
) -> Result<(), AgentRunError> {
    let failed = |reason| AgentRunError::Failed(reason);
    let mut command = crate::agent_cli::agent_command(executable);
    command
        .args(args)
        .current_dir(directory)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    let mut process = command
        .launch()
        .map_err(broke("Could not start the agent"))?;
    let mut stdin = process
        .stdin
        .take()
        .ok_or_else(|| failed("Could not start the agent"))?;
    let stdout = process
        .stdout
        .take()
        .ok_or_else(|| failed("Could not start the agent"))?;
    let stderr = process
        .stderr
        .take()
        .ok_or_else(|| failed("Could not start the agent"))?;
    let prompt = prompt.to_owned();

    let status = thread::scope(|scope| {
        scope.spawn(move || stdin.write_all(prompt.as_bytes()));
        let reader = scope.spawn(|| capture(stdout, &transcript.output, MAX_ANSWER_BYTES + 1));
        let errors = scope.spawn(|| capture(stderr, &transcript.errors, MAX_ANSWER_BYTES));
        let deadline = Instant::now() + timeout;
        let mut last_tick = Instant::now();
        let status = loop {
            match process.try_wait() {
                Ok(Some(status)) => break Ok(status),
                Ok(None) if Instant::now() >= deadline => {
                    let _ = process.kill();
                    let _ = process.wait();
                    break Err(AgentRunError::TimedOut);
                }
                Ok(None) => {
                    if last_tick.elapsed() >= Duration::from_secs(1) {
                        last_tick = Instant::now();
                        if tick().is_err() {
                            let _ = process.kill();
                            let _ = process.wait();
                            break Err(AgentRunError::Stopped);
                        }
                    }
                    thread::sleep(Duration::from_millis(100));
                }
                Err(_) => {
                    let _ = process.kill();
                    let _ = process.wait();
                    break Err(failed("Lost track of the agent process"));
                }
            }
        };
        let _ = errors.join();
        if reader.join().map_or(true, |read| read.is_err()) && status.is_ok() {
            return Err(failed("Could not read the agent's answer"));
        }
        status
    })?;
    if let Ok(mut code) = transcript.exit_code.lock() {
        *code = status.code();
    }
    if !status.success() {
        let lines = error_lines(&transcript.errors_text());
        return Err(AgentRunError::Exited(RunCause(
            match status.code() {
                Some(code) => format!("Exit code {code}\n{lines}"),
                None => format!("Stopped by a signal\n{lines}"),
            }
            .trim_end()
            .into(),
        )));
    }
    Ok(())
}

/// The schema with each `enum` listing a value once. Strict validators, such as Claude Code's,
/// reject a schema whose choices repeat, as when an asset is both footage and a library clip.
pub(crate) fn without_repeated_choices(mut schema: Value) -> Value {
    fn visit(value: &mut Value) {
        match value {
            Value::Object(object) => {
                if let Some(Value::Array(choices)) = object.get_mut("enum") {
                    let mut seen = Vec::with_capacity(choices.len());
                    choices.retain(|choice| {
                        let first = !seen.contains(choice);
                        if first {
                            seen.push(choice.clone());
                        }
                        first
                    });
                }
                object.values_mut().for_each(visit);
            }
            Value::Array(items) => items.iter_mut().for_each(visit),
            _ => {}
        }
    }
    visit(&mut schema);
    schema
}

/// The lines of an agent's error output that report an error, for crash reports. Agents also print
/// their progress there, which can quote the brief, so only error lines are kept, secrets masked.
pub(crate) fn error_lines(output: &str) -> String {
    let lines: Vec<String> = output
        .lines()
        .map(str::trim)
        .filter(|line| {
            let lower = line.to_lowercase();
            ["error", "fatal", "invalid", "panicked"]
                .iter()
                .any(|word| lower.starts_with(word) || lower.contains(&format!("{word}:")))
        })
        .map(|line| {
            crate::telemetry::mask_secrets(line)
                .chars()
                .take(600)
                .collect()
        })
        .collect();
    let start = lines.len().saturating_sub(3);
    lines[start..].join("\n")
}

/// The command line as the plugin declares it, with the schema left as a placeholder. It names
/// what was started, which is the program behind a command file when that was started in its
/// place, and its script by name only.
fn describe_command(start: &crate::command_files::Start, args: &[String]) -> String {
    let name = |path: &std::path::Path| {
        path.file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let leading = start.leading.iter().map(|path| name(path.as_ref()));
    std::iter::once(name(&start.program))
        .chain(leading.chain(args.iter().cloned()).map(|arg| {
            if arg.is_empty() || arg.contains(|c: char| c.is_whitespace() || c == '"' || c == '\'')
            {
                format!("'{}'", arg.replace('\'', "'\\''"))
            } else {
                arg.clone()
            }
        }))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The plugin's declared arguments for the given setting values. Values are used only when they
/// are plain words (and, for settings with choices, one of them), so they cannot add arguments.
pub(crate) fn setting_arguments(
    run: &StructuredRun,
    settings: &BTreeMap<String, Value>,
) -> Vec<String> {
    let plain = crate::plugin_catalog::plain_value;
    let on = |id: &str| settings.get(id) == Some(&Value::Bool(true));
    let mut arguments = Vec::new();
    for entry in &run.setting_args {
        if entry.when.as_deref().is_some_and(|id| !on(id))
            || entry.unless.as_deref().is_some_and(on)
        {
            continue;
        }
        match settings.get(&entry.setting) {
            Some(Value::Bool(true)) => arguments.extend(entry.args.iter().cloned()),
            Some(Value::Bool(false)) | None | Some(Value::Null) => {
                arguments.extend(entry.otherwise.iter().flatten().cloned())
            }
            Some(value) => {
                let text = match value {
                    Value::String(text) => text.trim().to_owned(),
                    Value::Number(number) if number.is_i64() => number.to_string(),
                    _ => String::new(),
                };
                if plain(&text) {
                    arguments.extend(entry.args.iter().map(|arg| arg.replace("{value}", &text)));
                } else {
                    arguments.extend(entry.otherwise.iter().flatten().cloned());
                }
            }
        }
    }
    arguments
}

/// The declared arguments with `{settings}` and `{images}` expanded; file placeholders stay as
/// written.
fn declared_args(
    run: &StructuredRun,
    places: &Placeholders<'_>,
    settings: &BTreeMap<String, Value>,
    images: &[std::path::PathBuf],
) -> Vec<String> {
    places
        .template
        .iter()
        .flat_map(|arg| match arg.as_str() {
            "{settings}" => setting_arguments(run, settings),
            "{images}" => image_arguments(run, images),
            "{ephemeral}" if places.keep => Vec::new(),
            "{ephemeral}" => run.ephemeral_args.clone().unwrap_or_default(),
            "{session}" => vec![places.session.unwrap_or_default().to_owned()],
            _ => vec![arg.clone()],
        })
        .collect()
}

/// The plugin's image arguments repeated for each image; none when it cannot take images.
fn image_arguments(run: &StructuredRun, images: &[std::path::PathBuf]) -> Vec<String> {
    let Some(template) = &run.image_args else {
        return Vec::new();
    };
    images
        .iter()
        .take(MAX_IMAGES)
        .flat_map(|path| {
            let path = path.to_string_lossy();
            template
                .iter()
                .map(move |arg| arg.replace("{imagePath}", &path))
        })
        .collect()
}

/// Whether the agent can look at images it is given.
pub(crate) fn accepts_images(plugin: &AgentPlugin) -> bool {
    plugin.cli.structured_run.as_ref().is_some_and(|run| {
        run.image_input.is_some()
            || run.image_args.is_some() && run.args.iter().any(|arg| arg == "{images}")
    })
}

/// The largest image sent inside a message; agents reject bigger ones.
const MAX_INLINE_IMAGE_BYTES: usize = 5 * 1024 * 1024;

fn image_media_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG") {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

/// The one JSON line a plugin's `imageInput` template makes from the prompt and the images.
fn image_stdin(
    input: &crate::plugin_catalog::ImageInput,
    prompt: &str,
    images: &[std::path::PathBuf],
) -> Result<String, Box<dyn Error>> {
    use base64::Engine as _;
    fn fill(value: &Value, prompt: &str, images: &[Value]) -> Value {
        match value {
            Value::String(text) if text == "{prompt}" => Value::String(prompt.to_owned()),
            Value::Array(items) => Value::Array(
                items
                    .iter()
                    .flat_map(|item| match item {
                        Value::String(text) if text == "{images}" => images.to_vec(),
                        _ => vec![fill(item, prompt, images)],
                    })
                    .collect(),
            ),
            Value::Object(fields) => Value::Object(
                fields
                    .iter()
                    .map(|(key, item)| (key.clone(), fill(item, prompt, images)))
                    .collect(),
            ),
            other => other.clone(),
        }
    }
    fn image(template: &Value, data: &str, media_type: &str) -> Value {
        match template {
            Value::String(text) if text == "{data}" => Value::String(data.to_owned()),
            Value::String(text) if text == "{mediaType}" => Value::String(media_type.to_owned()),
            Value::Array(items) => Value::Array(
                items
                    .iter()
                    .map(|item| image(item, data, media_type))
                    .collect(),
            ),
            Value::Object(fields) => Value::Object(
                fields
                    .iter()
                    .map(|(key, item)| (key.clone(), image(item, data, media_type)))
                    .collect(),
            ),
            other => other.clone(),
        }
    }
    // Images the agent cannot read, such as SVG logos or very large photos, are left out
    // rather than failing the run.
    let attached: Vec<Value> = images
        .iter()
        .filter_map(|path| {
            let bytes = fs::read(path)
                .ok()
                .filter(|bytes| bytes.len() <= MAX_INLINE_IMAGE_BYTES)?;
            let media_type = image_media_type(&bytes)?;
            let data = base64::engine::general_purpose::STANDARD.encode(bytes);
            Some(image(&input.image, &data, media_type))
        })
        .take(MAX_IMAGES)
        .collect();
    let mut line = serde_json::to_string(&fill(&input.stdin, prompt, &attached))?;
    line.push('\n');
    Ok(line)
}

/// The most images one agent run is shown.
pub(crate) const MAX_IMAGES: usize = 8;

fn expand_args(
    run: &StructuredRun,
    places: &Placeholders<'_>,
    settings: &BTreeMap<String, Value>,
    images: &[std::path::PathBuf],
    schema: &str,
    schema_path: &std::path::Path,
    output_path: &std::path::Path,
) -> Vec<std::ffi::OsString> {
    declared_args(run, places, settings, images)
        .into_iter()
        .map(|arg| match arg.as_str() {
            "{schema}" => schema.into(),
            "{schemaPath}" => schema_path.as_os_str().to_owned(),
            "{outputPath}" => output_path.as_os_str().to_owned(),
            other => other.into(),
        })
        .collect()
}

/// What `expand` makes of the schema as text, cut to what the command line takes beside the
/// other arguments and the `later` ones. The schema is given in `uses` of the arguments. `None`
/// when it cannot fit.
fn args_with_schema(
    expand: impl Fn(&str) -> Vec<std::ffi::OsString>,
    later: &[String],
    uses: usize,
    schema: &Value,
    checked_lists: &[String],
) -> Option<Vec<std::ffi::OsString>> {
    let others: Vec<String> = expand("")
        .iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let others = others.iter().chain(later).map(String::as_str);
    let room = crate::inline_schema::room_beside(others) / uses.max(1);
    crate::inline_schema::fitting(schema, checked_lists, room).map(|schema| expand(&schema))
}

fn last_line(bytes: &[u8]) -> &[u8] {
    bytes
        .split(|byte| *byte == b'\n')
        .rfind(|line| !line.trim_ascii().is_empty())
        .unwrap_or_default()
}

/// An agent that exited with an error, told by what it printed last when it says why: a failure
/// the creator can fix, or its message added to the cause.
fn with_declared_failure(
    run: &StructuredRun,
    error: AgentRunError,
    transcript: &AgentTranscript,
) -> AgentRunError {
    let AgentRunError::Exited(cause) = error else {
        return error;
    };
    let status = match run.result.source {
        StructuredSource::Stdout => transcript.output.lock().map(|bytes| bytes.clone()),
        StructuredSource::StdoutLastLine => transcript
            .output
            .lock()
            .map(|bytes| last_line(&bytes).to_vec()),
        StructuredSource::OutputFile => Ok(Vec::new()),
    }
    .unwrap_or_default();
    match declared_failure(run, &status) {
        Some(Ok(reason)) => AgentRunError::NeedsCreator(reason),
        Some(Err(message)) => {
            AgentRunError::Exited(RunCause(format!("{}\n{message}", cause.0).into()))
        }
        None => AgentRunError::Exited(cause),
    }
}

/// When the agent's last output says it failed, why: a reason the creator can fix, or the first
/// line of its message (secrets masked) for the report. `None` when it doesn't say.
fn declared_failure(run: &StructuredRun, document: &[u8]) -> Option<Result<CreatorReason, String>> {
    let document: Value = serde_json::from_slice(document).ok()?;
    let failed = document.pointer(run.result.error_pointer.as_deref()?)?;
    if failed.as_bool() != Some(true) {
        return None;
    }
    declared_message(run, &document)
}

/// The agent's own message in a document that says it failed. Never read otherwise: the same
/// place can hold the answer, which may quote the brief.
fn declared_message(
    run: &StructuredRun,
    document: &Value,
) -> Option<Result<CreatorReason, String>> {
    let message = document
        .pointer(run.result.error_message_pointer.as_deref()?)?
        .as_str()?;
    let lower = message.to_lowercase();
    if let Some(error) = run
        .result
        .creator_errors
        .iter()
        .find(|error| lower.contains(&error.contains.to_lowercase()))
    {
        return Some(Ok(error.reason));
    }
    let line = message
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())?;
    Some(Err(crate::telemetry::mask_secrets(line)
        .chars()
        .take(600)
        .collect()))
}

fn extract_answer(run: &StructuredRun, document: &[u8]) -> Result<Value, AgentRunError> {
    let unreadable = AgentRunError::Failed("The agent's answer was not valid JSON");
    let document: Value = serde_json::from_slice(document).map_err(crate::refused(unreadable))?;
    if let Some(pointer) = &run.result.error_pointer
        && document.pointer(pointer).and_then(Value::as_bool) == Some(true)
    {
        const UNFINISHED: &str = "The agent reported that it could not finish";
        return Err(match declared_message(run, &document) {
            Some(Ok(reason)) => AgentRunError::NeedsCreator(reason),
            Some(Err(message)) => AgentRunError::Broke(UNFINISHED, RunCause(message.into())),
            None => AgentRunError::Failed(UNFINISHED),
        });
    }
    let answer = match run.result.pointer.as_deref() {
        None | Some("") => document,
        Some(pointer) => document
            .pointer(pointer)
            .cloned()
            .ok_or(AgentRunError::Failed("The agent's answer was missing"))?,
    };
    // Some CLIs return the structured answer as a JSON string.
    match answer {
        Value::String(text) => serde_json::from_str(&text).map_err(crate::refused(
            AgentRunError::Failed("The agent's answer was not valid JSON"),
        )),
        other => Ok(other),
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn repeated_choices_are_listed_once_at_any_depth() {
        let schema = serde_json::json!({"properties": {"cuts": {"items": {"properties": {
            "layers": {"items": {"properties": {"assetId": {"enum": [7, 9, 7, 9, 3]}}}},
            "kind": {"enum": ["clip", "clip"]},
        }}}}});
        let schema = super::without_repeated_choices(schema);
        let cut = &schema["properties"]["cuts"]["items"]["properties"];
        assert_eq!(
            cut["layers"]["items"]["properties"]["assetId"]["enum"],
            serde_json::json!([7, 9, 3])
        );
        assert_eq!(cut["kind"]["enum"], serde_json::json!(["clip"]));
    }

    #[test]
    fn reports_keep_only_the_error_lines_of_agent_output() {
        let output = "Planning the cut for the brief about my new cube\n\
            Error: --json-schema is not a valid JSON Schema: enum must NOT have duplicate items\n\
            thinking about the hook\nERROR: request failed with key sk-ant-abcdefghijklmnopqrstuvwxyz0123\n";
        let lines = super::error_lines(output);
        assert!(
            lines.starts_with("Error: --json-schema is not a valid JSON Schema"),
            "{lines}"
        );
        assert!(
            !lines.contains("cube") && !lines.contains("hook"),
            "{lines}"
        );
        assert!(!lines.contains("abcdefghijklmnopqrstuvwxyz0123"), "{lines}");
        assert_eq!(lines.lines().count(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn an_agent_that_exits_saying_why_is_told_by_its_last_event() {
        use crate::plugin_catalog::{CreatorError, CreatorReason};
        let mut events = run(
            StructuredSource::StdoutLastLine,
            Some("/structured_output"),
            Some("/is_error"),
        );
        events.result.error_message_pointer = Some("/result".into());
        events.result.creator_errors = vec![CreatorError {
            contains: "Not logged in".into(),
            reason: CreatorReason::SignedOut,
        }];
        let exit = |line: &str| {
            let work = tempfile::tempdir().unwrap();
            let transcript = super::AgentTranscript::default();
            let error = super::run_agent_process(
                "/bin/sh".into(),
                vec![
                    "-c".into(),
                    format!("echo '{{\"type\":\"system\"}}'; echo '{line}'; exit 1").into(),
                ],
                work.path(),
                "",
                std::time::Duration::from_secs(20),
                &transcript,
                || Ok(()),
            )
            .unwrap_err();
            super::with_declared_failure(&events, error, &transcript)
        };
        assert_eq!(
            exit(r#"{"is_error":true,"result":"Not logged in - Please run /login"}"#),
            AgentRunError::NeedsCreator(CreatorReason::SignedOut)
        );
        let other = exit(r#"{"is_error":true,"result":"API Error: 529 Overloaded"}"#);
        assert!(matches!(other, AgentRunError::Exited(_)));
        let cause = std::error::Error::source(&other).unwrap().to_string();
        assert!(
            cause.starts_with("Exit code 1") && cause.ends_with("API Error: 529 Overloaded"),
            "{cause}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn an_agent_that_exits_with_an_error_reports_its_error_lines() {
        let work = tempfile::tempdir().unwrap();
        let transcript = super::AgentTranscript::default();
        let result = super::run_agent_process(
            "/bin/sh".into(),
            vec![
                "-c".into(),
                "echo 'reading the brief' >&2; echo 'Error: bad schema' >&2; exit 3".into(),
            ],
            work.path(),
            "",
            std::time::Duration::from_secs(20),
            &transcript,
            || Ok(()),
        );
        let error = result.unwrap_err();
        assert_eq!(error.to_string(), super::EXITED);
        assert!(matches!(error, super::AgentRunError::Exited(_)));
        let chain = crate::error_chain(&error);
        assert!(
            chain.contains("Exit code 3") && chain.contains("Error: bad schema"),
            "{chain}"
        );
        assert!(!chain.contains("reading the brief"), "{chain}");
    }

    #[test]
    fn image_input_puts_images_and_prompt_in_one_stdin_line() {
        let input: crate::plugin_catalog::ImageInput = serde_json::from_value(serde_json::json!({
            "args": ["--input-format", "stream-json"],
            "stdin": {"type": "user", "message": {"content": ["{images}", {"type": "text", "text": "{prompt}"}]}},
            "image": {"type": "image", "source": {"media_type": "{mediaType}", "data": "{data}"}}
        }))
        .unwrap();
        let work = tempfile::tempdir().unwrap();
        let png = work.path().join("a.png");
        std::fs::write(&png, b"\x89PNG\r\n\x1a\nrest").unwrap();
        let jpeg = work.path().join("b.jpg");
        std::fs::write(&jpeg, [0xFF, 0xD8, 0xFF, 0xE0]).unwrap();
        let line = super::image_stdin(&input, "Check the joins", &[png, jpeg]).unwrap();
        assert!(line.ends_with('\n') && line.matches('\n').count() == 1);
        let value: Value = serde_json::from_str(line.trim()).unwrap();
        let content = value["message"]["content"].as_array().unwrap();
        assert_eq!(content.len(), 3);
        assert_eq!(content[0]["source"]["media_type"], "image/png");
        assert_eq!(content[1]["source"]["media_type"], "image/jpeg");
        assert_eq!(content[1]["source"]["data"], "/9j/4A==");
        assert_eq!(content[2]["text"], "Check the joins");
        let text = work.path().join("c.svg");
        std::fs::write(&text, b"<svg/>").unwrap();
        let webp = work.path().join("d.webp");
        std::fs::write(&webp, b"RIFF\x10\0\0\0WEBPVP8 rest").unwrap();
        let line = super::image_stdin(&input, "x", &[text, webp]).unwrap();
        let value: Value = serde_json::from_str(line.trim()).unwrap();
        let content = value["message"]["content"].as_array().unwrap();
        assert_eq!(content.len(), 2, "the SVG is left out");
        assert_eq!(content[0]["source"]["media_type"], "image/webp");
    }
    use super::*;
    use crate::plugin_catalog::StructuredResult;

    fn run(source: StructuredSource, pointer: Option<&str>, error: Option<&str>) -> StructuredRun {
        StructuredRun {
            args: vec!["{schema}".into(), "{outputPath}".into()],
            setting_args: Vec::new(),
            work_folder_setting: None,
            image_args: None,
            image_input: None,
            progress: Vec::new(),
            result: StructuredResult {
                source,
                pointer: pointer.map(Into::into),
                error_pointer: error.map(Into::into),
                error_message_pointer: None,
                creator_errors: Vec::new(),
            },
            ephemeral_args: None,
            resume: None,
        }
    }

    #[test]
    fn the_agent_s_own_failure_message_is_read_only_when_it_says_it_failed() {
        use crate::plugin_catalog::{CreatorError, CreatorReason};
        let mut events = run(
            StructuredSource::StdoutLastLine,
            Some("/structured_output"),
            Some("/is_error"),
        );
        events.result.error_message_pointer = Some("/result".into());
        events.result.creator_errors = vec![CreatorError {
            contains: "not logged in".into(),
            reason: CreatorReason::SignedOut,
        }];
        let signed_out =
            br#"{"type":"result","is_error":true,"result":"Not logged in \u00b7 Please run /login"}"#;
        assert_eq!(
            super::declared_failure(&events, signed_out),
            Some(Ok(CreatorReason::SignedOut))
        );
        assert_eq!(
            extract_answer(&events, signed_out).unwrap_err(),
            AgentRunError::NeedsCreator(CreatorReason::SignedOut)
        );
        let other =
            br#"{"is_error":true,"result":"API Error: 500 sk-ant-api03-abcdefghijklmnopqrstuvwxyz\nmore"}"#;
        let Some(Err(message)) = super::declared_failure(&events, other) else {
            panic!("a message for the report");
        };
        assert!(message.starts_with("API Error: 500") && !message.contains("abcdefghijklmnop"));
        assert!(!message.contains("more"));
        // A finished answer's text is never read as a message.
        let answered = br#"{"is_error":false,"result":"The brief says not logged in","structured_output":{"a":1}}"#;
        assert_eq!(super::declared_failure(&events, answered), None);
        assert_eq!(extract_answer(&events, answered).unwrap()["a"], 1);
        // Without a message pointer, as before schema 19.
        let plain = run(
            StructuredSource::StdoutLastLine,
            Some("/structured_output"),
            Some("/is_error"),
        );
        assert_eq!(super::declared_failure(&plain, signed_out), None);
    }

    #[test]
    fn answers_are_read_from_pointers_and_reported_failures_are_errors() {
        let stdout = run(
            StructuredSource::Stdout,
            Some("/structured_output"),
            Some("/is_error"),
        );
        assert_eq!(
            extract_answer(
                &stdout,
                br#"{"is_error":false,"structured_output":{"summary":"ok"}}"#
            )
            .unwrap(),
            serde_json::json!({"summary": "ok"})
        );
        assert!(extract_answer(&stdout, br#"{"is_error":true,"structured_output":{}}"#).is_err());
        assert!(extract_answer(&stdout, br#"{"is_error":false}"#).is_err());
        assert_eq!(
            last_line(b"{\"type\":\"system\"}\n{\"structured_output\":{\"a\":1}}\n\n"),
            br#"{"structured_output":{"a":1}}"#
        );
        let file = run(StructuredSource::OutputFile, None, None);
        assert_eq!(
            extract_answer(&file, br#"{"a":1}"#).unwrap(),
            serde_json::json!({"a": 1})
        );
        assert_eq!(
            extract_answer(&file, br#""{\"a\":1}""#).unwrap(),
            serde_json::json!({"a": 1})
        );
        assert!(extract_answer(&file, b"not json").is_err());
    }

    #[test]
    fn a_schema_given_as_an_argument_is_cut_to_what_the_command_line_takes() {
        let expand = |schema: &str| -> Vec<std::ffi::OsString> {
            vec!["--json-schema".into(), schema.into(), "--print".into()]
        };
        let later = ["--input-format".to_string(), "stream-json".to_string()];
        let others = [
            "--json-schema",
            "",
            "--print",
            "--input-format",
            "stream-json",
        ];
        let room = crate::inline_schema::room_beside(others);
        // More ids than any system takes on a command line.
        let ids: Vec<i64> = (1_000_000..1_040_000).collect();
        let (schema, lists) = crate::inline_schema::unmarked(serde_json::json!({
            "type": "object",
            "properties": {
                "assetId": crate::inline_schema::checked(&ids),
                "kind": {"enum": ["clip", "image"]},
            },
        }));
        assert!(schema.to_string().len() > 300_000);

        let args = super::args_with_schema(expand, &later, 1, &schema, &lists).unwrap();
        let given = args[1].to_str().unwrap();
        assert!(crate::inline_schema::on_windows_line(given) <= room);
        assert_eq!(
            serde_json::from_str::<Value>(given).unwrap(),
            serde_json::json!({
                "type": "object",
                "properties": {"assetId": {"type": "integer"}, "kind": {"enum": ["clip", "image"]}},
            })
        );
        assert_eq!(args[0], "--json-schema");
        assert_eq!(args[2], "--print");

        // A list its step doesn't check is never left out, so this one cannot be given.
        let unchecked = serde_json::json!({"properties": {"clipId": {"enum": ids}}});
        assert_eq!(
            super::args_with_schema(expand, &later, 1, &unchecked, &[]),
            None
        );
    }

    #[test]
    fn placeholders_expand_only_as_whole_arguments() {
        let declared = StructuredRun {
            args: vec![
                "--schema".into(),
                "{schema}".into(),
                "x{schema}".into(),
                "{schemaPath}".into(),
                "{outputPath}".into(),
            ],
            setting_args: Vec::new(),
            work_folder_setting: None,
            image_args: None,
            image_input: None,
            progress: Vec::new(),
            result: StructuredResult {
                source: StructuredSource::OutputFile,
                pointer: None,
                error_pointer: None,
                error_message_pointer: None,
                creator_errors: Vec::new(),
            },
            ephemeral_args: None,
            resume: None,
        };
        let args = expand_args(
            &declared,
            &Placeholders {
                template: &declared.args,
                keep: false,
                session: None,
            },
            &BTreeMap::new(),
            &[],
            "{}",
            std::path::Path::new("/s.json"),
            std::path::Path::new("/o.json"),
        );
        assert_eq!(
            args,
            ["--schema", "{}", "x{schema}", "/s.json", "/o.json"].map(std::ffi::OsString::from)
        );
    }

    #[test]
    fn settings_choose_declared_arguments_and_reject_unsafe_values() {
        use crate::plugin_catalog::SettingArgs;
        let declared = StructuredRun {
            args: vec!["exec".into(), "{settings}".into(), "-".into()],
            setting_args: vec![
                SettingArgs {
                    setting: "web-search".into(),
                    args: vec!["-c".into(), "web_search=\"live\"".into()],
                    otherwise: Some(vec!["-c".into(), "web_search=\"disabled\"".into()]),
                    when: None,
                    unless: None,
                },
                SettingArgs {
                    setting: "model".into(),
                    args: vec!["-m".into(), "{value}".into()],
                    otherwise: None,
                    when: None,
                    unless: None,
                },
            ],
            work_folder_setting: None,
            image_args: None,
            image_input: None,
            progress: Vec::new(),
            result: StructuredResult {
                source: StructuredSource::Stdout,
                pointer: None,
                error_pointer: None,
                error_message_pointer: None,
                creator_errors: Vec::new(),
            },
            ephemeral_args: None,
            resume: None,
        };
        let places = Placeholders {
            template: &declared.args,
            keep: false,
            session: None,
        };
        let settings = BTreeMap::from([
            ("web-search".to_owned(), serde_json::json!(true)),
            ("model".to_owned(), serde_json::json!("gpt-5.1")),
        ]);
        assert_eq!(
            declared_args(&declared, &places, &settings, &[]),
            ["exec", "-c", "web_search=\"live\"", "-m", "gpt-5.1", "-"]
        );
        let unsafe_model = BTreeMap::from([("model".to_owned(), serde_json::json!("x --yolo"))]);
        assert_eq!(
            declared_args(&declared, &places, &unsafe_model, &[]),
            ["exec", "-c", "web_search=\"disabled\"", "-"]
        );
    }

    #[test]
    fn setting_arguments_can_depend_on_another_setting() {
        use crate::plugin_catalog::SettingArgs;
        let entry = |setting: &str, args: &[&str], otherwise: &[&str]| SettingArgs {
            setting: setting.into(),
            args: args.iter().map(|arg| arg.to_string()).collect(),
            otherwise: Some(otherwise.iter().map(|arg| arg.to_string()).collect()),
            when: None,
            unless: None,
        };
        let declared = StructuredRun {
            args: vec!["{settings}".into(), "{schema}".into()],
            setting_args: vec![
                entry("tools", &["--write"], &["--read-only"]),
                SettingArgs {
                    unless: Some("tools".into()),
                    ..entry("web", &["--tools", "web"], &["--tools", ""])
                },
                SettingArgs {
                    when: Some("tools".into()),
                    ..entry("web", &[], &["--deny", "web"])
                },
            ],
            work_folder_setting: Some("tools".into()),
            image_args: None,
            image_input: None,
            progress: Vec::new(),
            result: StructuredResult {
                source: StructuredSource::Stdout,
                pointer: None,
                error_pointer: None,
                error_message_pointer: None,
                creator_errors: Vec::new(),
            },
            ephemeral_args: None,
            resume: None,
        };
        let arguments = |tools: bool, web: bool| {
            setting_arguments(
                &declared,
                &BTreeMap::from([
                    ("tools".to_owned(), serde_json::json!(tools)),
                    ("web".to_owned(), serde_json::json!(web)),
                ]),
            )
        };
        assert_eq!(arguments(false, false), ["--read-only", "--tools", ""]);
        assert_eq!(arguments(false, true), ["--read-only", "--tools", "web"]);
        assert_eq!(arguments(true, false), ["--write", "--deny", "web"]);
        assert_eq!(arguments(true, true), ["--write"]);
    }

    #[test]
    #[cfg_attr(core_only, ignore = "needs the bundled default plugins")]
    fn sessions_are_kept_only_when_a_follow_up_is_expected() {
        for id in ["codex", "claude-code"] {
            let plugin = crate::agent_plugin(id).unwrap();
            assert!(resumes_sessions(plugin), "{id}");
            let run = plugin.cli.structured_run.as_ref().unwrap();
            let ephemeral = run.ephemeral_args.clone().unwrap();
            let one_off = Placeholders {
                template: &run.args,
                keep: false,
                session: None,
            };
            let kept = Placeholders {
                template: &run.args,
                keep: true,
                session: None,
            };
            let resume = &run.resume.as_ref().unwrap().args;
            let follow_up = Placeholders {
                template: resume,
                keep: true,
                session: Some("abc-123"),
            };
            let settings = BTreeMap::new();
            let has = |args: Vec<String>, wanted: &[String]| {
                args.windows(wanted.len()).any(|window| window == wanted)
            };
            assert!(has(
                declared_args(run, &one_off, &settings, &[]),
                &ephemeral
            ));
            assert!(!has(declared_args(run, &kept, &settings, &[]), &ephemeral));
            let resumed = declared_args(run, &follow_up, &settings, &[]);
            assert!(resumed.iter().any(|arg| arg == "abc-123"));
            assert!(!has(resumed, &ephemeral));
        }
    }

    #[test]
    #[cfg_attr(core_only, ignore = "needs the bundled default plugins")]
    fn the_session_id_comes_from_the_declared_stream() {
        let codex = crate::agent_plugin("codex").unwrap();
        let claude = crate::agent_plugin("claude-code").unwrap();
        let resume = |plugin: &AgentPlugin| {
            plugin
                .cli
                .structured_run
                .as_ref()
                .unwrap()
                .resume
                .clone()
                .unwrap()
        };
        let transcript = AgentTranscript::default();
        transcript.errors.lock().unwrap().extend_from_slice(
            b"OpenAI Codex\n--------\nsession id: 01a2032b-7288-76b0-9171-c6b6877284bc\n",
        );
        assert_eq!(
            reported_session(&resume(codex), &transcript).as_deref(),
            Some("01a2032b-7288-76b0-9171-c6b6877284bc")
        );
        let transcript = AgentTranscript::default();
        transcript.output.lock().unwrap().extend_from_slice(
            b"{\"type\":\"system\",\"session_id\":\"385e96d5-d01e\"}\n{\"session_id\":\"../x\"}\n",
        );
        assert_eq!(
            reported_session(&resume(claude), &transcript).as_deref(),
            Some("385e96d5-d01e")
        );
        let transcript = AgentTranscript::default();
        transcript
            .output
            .lock()
            .unwrap()
            .extend_from_slice(b"{\"session_id\":\"a b\"}\n");
        assert_eq!(reported_session(&resume(claude), &transcript), None);
    }
}
