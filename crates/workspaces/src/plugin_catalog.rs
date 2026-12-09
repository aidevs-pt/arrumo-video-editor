use std::{
    collections::{BTreeMap, HashSet},
    error::Error,
    io,
    sync::OnceLock,
};

use serde::{Deserialize, Serialize};

use crate::{
    OrReport, PluginCode, PluginPackageInfo, PluginSetting, RegistryReleaseSource, WorkspaceStore,
};

pub const SUPPORTED_PLUGIN_MANIFEST_SCHEMAS: [u32; 21] = [
    1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21,
];

pub const MAX_PLUGIN_MANIFEST_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginManifest {
    schema_version: u32,
    pub id: String,
    pub name: String,
    pub description: String,
    pub capabilities: BTreeMap<String, PluginCapability>,
    #[serde(
        default,
        deserialize_with = "deserialize_present",
        skip_serializing_if = "Option::is_none"
    )]
    pub settings: Option<Vec<PluginSetting>>,
    #[serde(
        default,
        deserialize_with = "deserialize_present",
        skip_serializing_if = "Option::is_none"
    )]
    pub code: Option<PluginCode>,
    #[serde(
        default,
        deserialize_with = "deserialize_present",
        skip_serializing_if = "Option::is_none"
    )]
    pub actions: Option<Vec<crate::PluginAction>>,
    #[serde(
        default,
        deserialize_with = "deserialize_present",
        skip_serializing_if = "Option::is_none"
    )]
    pub agent_provider: Option<ProviderDescriptor>,
    /// Schema 17: draws animation layers agents write as web pages; see `canvas_render`.
    #[serde(
        default,
        deserialize_with = "deserialize_present",
        skip_serializing_if = "Option::is_none"
    )]
    pub canvas_renderer: Option<crate::canvas_render::CanvasRendererDescriptor>,
    /// What the plugin adds, shown once in the plugin tour after it arrives (schema 8).
    #[serde(
        default,
        deserialize_with = "deserialize_present",
        skip_serializing_if = "Option::is_none"
    )]
    pub introduction: Option<PluginIntroduction>,
    /// Path inside the package of the SVG the plugin is shown with (schema 8).
    #[serde(
        default,
        deserialize_with = "deserialize_present",
        skip_serializing_if = "Option::is_none"
    )]
    pub icon: Option<String>,
    /// Who owns a brand mark used as the icon, shown beside it (schema 8).
    #[serde(
        default,
        deserialize_with = "deserialize_present",
        skip_serializing_if = "Option::is_none"
    )]
    pub icon_notice: Option<String>,
    /// The plugin's own text in other languages, keyed `es` and `pt` (schema 8).
    #[serde(
        default,
        deserialize_with = "deserialize_present",
        skip_serializing_if = "Option::is_none"
    )]
    pub translations: Option<BTreeMap<String, crate::plugin_text::PluginTranslation>>,
}

/// Text in the app's languages, keyed `en`, `es` and `pt`; English is required and used when a
/// translation is missing.
pub type LocalizedText = BTreeMap<String, String>;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginIntroduction {
    pub headline: LocalizedText,
    pub body: LocalizedText,
}

impl PluginIntroduction {
    fn valid(&self) -> bool {
        let text = |map: &LocalizedText, limit: usize| {
            map.contains_key("en")
                && map.iter().all(|(language, value)| {
                    matches!(language.as_str(), "en" | "es" | "pt")
                        && !blank(value)
                        && value.chars().count() <= limit
                })
        };
        text(&self.headline, 80) && text(&self.body, 320)
    }
}

pub(crate) fn deserialize_present<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PluginCapability {
    pub name: String,
    pub description: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderDescriptor {
    pub label: String,
    pub setup_url: String,
    pub(crate) cli: AgentCli,
    /// Schema 18: how to give the agent the Arrumo skill and MCP server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) connect: Option<AgentConnect>,
}

/// Where the agent keeps user-level skills (`directory` in the folder `homeEnv` names, else in
/// `home` inside the user's home folder) and the agent CLI arguments that add, read and remove a
/// user-level MCP server. `{name}` and `{program}` are only replaced as whole arguments.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AgentConnect {
    pub skills: SkillsFolder,
    pub mcp: McpCommands,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SkillsFolder {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home_env: Option<String>,
    pub home: String,
    pub directory: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct McpCommands {
    pub add: Vec<String>,
    pub remove: Vec<String>,
    pub get: Vec<String>,
}

fn home_relative(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 64
        && path.split('/').all(|part| {
            !part.is_empty()
                && part != ".."
                && part != "."
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
        })
}

impl AgentConnect {
    fn valid(&self) -> bool {
        let arguments = |args: &[String], needs: &[&str]| {
            (1..=16).contains(&args.len())
                && args
                    .iter()
                    .all(|arg| !arg.is_empty() && arg.len() <= 128 && !arg.contains('\0'))
                && needs
                    .iter()
                    .all(|placeholder| args.iter().any(|arg| arg == placeholder))
        };
        self.skills.home_env.as_deref().is_none_or(|name| {
            (1..=64).contains(&name.len())
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
        }) && home_relative(&self.skills.home)
            && home_relative(&self.skills.directory)
            && arguments(&self.mcp.add, &["{name}", "{program}"])
            && arguments(&self.mcp.remove, &["{name}"])
            && arguments(&self.mcp.get, &["{name}"])
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AgentCli {
    pub executable: String,
    pub auth_status_args: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structured_run: Option<StructuredRun>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_run: Option<ImageRun>,
    /// Schema 11: how to read the agent's remaining allowance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_run: Option<UsageRun>,
    /// Schema 12: the allowance the agent reports in its run output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_event: Option<UsageEvent>,
    /// Schema 16: the allowance a command of the agent prints as text without using it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_text: Option<UsageText>,
}

/// A command that prints the agent's allowance as text without using any of it, such as a usage
/// report. Each window's pattern captures the share used (`used`, in percent) and may capture when
/// it resets (`resets`, in local time, like `Dec 3, 2:59am` or `2:59pm`).
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct UsageText {
    pub args: Vec<String>,
    pub windows: Vec<TextWindow>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct TextWindow {
    pub pattern: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minutes: Option<i64>,
}

impl UsageText {
    fn valid(&self) -> bool {
        (1..=8).contains(&self.args.len())
            && self
                .args
                .iter()
                .all(|arg| (1..=256).contains(&arg.len()) && !arg.contains('\0'))
            && (1..=4).contains(&self.windows.len())
            && self.windows.iter().all(|window| {
                window.pattern.len() <= 512
                    && regex::Regex::new(&window.pattern).is_ok_and(|pattern| {
                        pattern.capture_names().flatten().any(|name| name == "used")
                    })
                    && window
                        .minutes
                        .is_none_or(|minutes| (1..=525_600).contains(&minutes))
            })
    }

    /// Every declared window found in `output`, by declaration index, with reset times read as
    /// local time after `now`.
    pub(crate) fn read(
        &self,
        output: &str,
        now: chrono::DateTime<chrono::Local>,
    ) -> Vec<(usize, crate::agent_cli::AgentUsage)> {
        self.windows
            .iter()
            .enumerate()
            .filter_map(|(index, window)| {
                let found = regex::Regex::new(&window.pattern).ok()?.captures(output)?;
                let used: f64 = found.name("used")?.as_str().trim().parse().ok()?;
                used.is_finite().then(|| {
                    let resets = found
                        .name("resets")
                        .and_then(|text| local_reset(text.as_str(), now));
                    (index, (used.clamp(0.0, 100.0), resets, window.minutes))
                })
            })
            .collect()
    }
}

/// `Dec 3, 2:59am`, `Dec 3 2pm` or `2:59pm` as the next such local time after `now`, in Unix seconds.
fn local_reset(text: &str, now: chrono::DateTime<chrono::Local>) -> Option<i64> {
    use chrono::{Datelike, Duration, NaiveDate, NaiveTime, TimeZone};
    static FORMAT: OnceLock<regex::Regex> = OnceLock::new();
    let found = FORMAT
        .get_or_init(|| {
            regex::Regex::new(
                r"(?i)^\s*(?:(?P<month>[a-z]{3})[a-z]*\.? (?P<day>\d{1,2}),? )?(?P<hour>\d{1,2})(?::(?P<minute>\d{2}))?\s*(?P<half>[ap])\.?m\.?\s*$",
            )
            .expect("valid reset format")
        })
        .captures(text)?;
    let mut hour: u32 = found["hour"].parse().ok()?;
    if !(1..=12).contains(&hour) {
        return None;
    }
    hour %= 12;
    if found["half"].eq_ignore_ascii_case("p") {
        hour += 12;
    }
    let minute = found
        .name("minute")
        .map_or(Some(0), |minute| minute.as_str().parse().ok())?;
    let time = NaiveTime::from_hms_opt(hour, minute, 0)?;
    let today = now.date_naive();
    let candidates: Vec<NaiveDate> = match (found.name("month"), found.name("day")) {
        (Some(month), Some(day)) => {
            let month = [
                "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
            ]
            .iter()
            .position(|name| name.eq_ignore_ascii_case(month.as_str()))?
                as u32
                + 1;
            let day = day.as_str().parse().ok()?;
            [today.year(), today.year() + 1]
                .into_iter()
                .filter_map(|year| NaiveDate::from_ymd_opt(year, month, day))
                .collect()
        }
        _ => vec![today, today + Duration::days(1)],
    };
    candidates
        .into_iter()
        .filter_map(|date| {
            chrono::Local
                .from_local_datetime(&date.and_time(time))
                .earliest()
        })
        .find(|at| *at > now - Duration::minutes(1))
        .map(|at| at.timestamp())
}

/// An event the agent prints during ordinary runs that reports its allowance: the line whose
/// `typePointer` equals `typeValue`, with windows naming the share used and when it resets.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct UsageEvent {
    pub type_pointer: String,
    pub type_value: String,
    pub windows: Vec<EventWindow>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct EventWindow {
    pub used: String,
    pub scale: UsageScale,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minutes: Option<i64>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum UsageScale {
    Fraction,
    Percent,
}

impl UsageEvent {
    fn valid(&self) -> bool {
        let pointer = |value: &str| value.starts_with('/') && value.len() <= 128;
        pointer(&self.type_pointer)
            && (1..=64).contains(&self.type_value.len())
            && (1..=4).contains(&self.windows.len())
            && self.windows.iter().all(|window| {
                pointer(&window.used)
                    && window.resets_at.as_deref().is_none_or(pointer)
                    && window
                        .minutes
                        .is_none_or(|minutes| (1..=525_600).contains(&minutes))
            })
    }

    /// Every declared window in the last matching line of `output`, by declaration index.
    pub(crate) fn read(&self, output: &str) -> Option<Vec<(usize, crate::agent_cli::AgentUsage)>> {
        output.lines().rev().find_map(|line| {
            let event: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
            if event.pointer(&self.type_pointer)?.as_str()? != self.type_value {
                return None;
            }
            let windows: Vec<_> = self
                .windows
                .iter()
                .enumerate()
                .filter_map(|(index, window)| {
                    let used = event.pointer(&window.used)?.as_f64()?;
                    let percent = match window.scale {
                        UsageScale::Fraction => used * 100.0,
                        UsageScale::Percent => used,
                    };
                    percent.is_finite().then(|| {
                        (
                            index,
                            (
                                percent.clamp(0.0, 100.0),
                                window
                                    .resets_at
                                    .as_deref()
                                    .and_then(|at| event.pointer(at)?.as_i64()),
                                window.minutes,
                            ),
                        )
                    })
                })
                .collect();
            (!windows.is_empty()).then_some(windows)
        })
    }
}

/// Reads the agent's allowance without using it: the CLI is started with `args`, each `input`
/// value is written to its stdin as one JSON line, and the first printed JSON line whose `id`
/// equals `responseId` is read. Each window names JSON pointers to the share used, in percent,
/// and optionally its reset time (Unix seconds) and length in minutes.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct UsageRun {
    pub args: Vec<String>,
    pub input: Vec<serde_json::Value>,
    pub response_id: serde_json::Value,
    pub windows: Vec<UsageWindow>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct UsageWindow {
    pub used_percent: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minutes: Option<String>,
}

impl UsageRun {
    fn valid(&self) -> bool {
        let pointer = |value: &str| value.starts_with('/') && value.len() <= 128;
        (1..=4).contains(&self.args.len())
            && self.args.iter().all(|arg| identifier(arg))
            && (1..=8).contains(&self.input.len())
            && self.input.iter().all(|line| {
                line.is_object() && serde_json::to_vec(line).is_ok_and(|bytes| bytes.len() <= 1024)
            })
            && (self.response_id.is_u64()
                || self
                    .response_id
                    .as_str()
                    .is_some_and(|id| (1..=64).contains(&id.len())))
            && (1..=4).contains(&self.windows.len())
            && self.windows.iter().all(|window| {
                pointer(&window.used_percent)
                    && window.resets_at.as_deref().is_none_or(pointer)
                    && window.minutes.as_deref().is_none_or(pointer)
            })
    }
}

/// An agent run that makes one image with the agent's own image tool. The prompt goes to stdin;
/// the agent prints JSON events, one of which names its session, and leaves the image in a folder
/// named after that session.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ImageRun {
    pub args: Vec<String>,
    /// JSON Pointer to the session ID in one of the printed events.
    pub session_pointer: String,
    pub output_directory: ImageOutputDirectory,
}

/// Where the agent leaves images: `path` (with `{session}`) under the directory named by the
/// environment variable `env`, or under `fallback` inside the home directory when it is unset.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ImageOutputDirectory {
    pub env: String,
    pub fallback: String,
    pub path: String,
}

impl ImageRun {
    fn valid(&self) -> bool {
        let segment = |part: &str| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
        };
        let relative = |path: &str, session: bool| {
            path.len() <= 128
                && path
                    .split('/')
                    .all(|part| segment(part) || (session && part == "{session}"))
                && (!session || path.split('/').any(|part| part == "{session}"))
        };
        (1..=40).contains(&self.args.len())
            && self
                .args
                .iter()
                .all(|arg| arg.len() <= 512 && !arg.contains('\0'))
            && self.session_pointer.len() <= 128
            && self.session_pointer.starts_with('/')
            && self
                .session_pointer
                .split('/')
                .skip(1)
                .all(|part| !part.is_empty())
            && !self.output_directory.env.is_empty()
            && self.output_directory.env.len() <= 64
            && self
                .output_directory
                .env
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
            && relative(&self.output_directory.fallback, false)
            && relative(&self.output_directory.path, true)
    }
}

/// A non-interactive agent run declared by the provider: the prompt goes to stdin and the answer
/// must follow a JSON Schema passed through `{schema}` or `{schemaPath}`.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct StructuredRun {
    pub args: Vec<String>,
    /// Arguments chosen by the plugin's settings, inserted at `{settings}`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub setting_args: Vec<SettingArgs>,
    /// Schema 14: a boolean setting that, while on, lets the agent write files and run commands.
    /// The host then gives it a work folder kept for the whole video run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_folder_setting: Option<String>,
    /// Arguments attaching one image, repeated per image at `{images}`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_args: Option<Vec<String>>,
    /// Schema 13: images sent inside a structured stdin message instead of as arguments.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_input: Option<ImageInput>,
    /// Patterns that turn the agent's printed lines into steps creators can follow.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub progress: Vec<ProgressPattern>,
    pub result: StructuredResult,
    /// Arguments that stop the agent keeping its session, inserted at `{ephemeral}` when no
    /// follow-up is expected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ephemeral_args: Option<Vec<String>>,
    /// How to send a follow-up message to the same session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<ResumeRun>,
}

/// With images attached, `args` join the run and stdin is one JSON line from `stdin`: the string
/// `"{prompt}"` becomes the prompt and an array element `"{images}"` becomes one `image` per
/// image, with `"{data}"` as its base64 bytes and `"{mediaType}"` as its type.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ImageInput {
    pub args: Vec<String>,
    pub stdin: serde_json::Value,
    pub image: serde_json::Value,
}

/// A follow-up run in an earlier session: `args` replace the run's arguments, with `{session}`
/// for the session ID read from the agent's output.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ResumeRun {
    pub args: Vec<String>,
    pub session: SessionSource,
    /// Where the agent keeps session files, so Arrumo can remove the ones it kept once they
    /// are no longer needed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cleanup: Option<SessionCleanup>,
}

/// Session files live under `directory` in the agent's home (`homeEnv` when set to an absolute
/// path, else `home` in the user's home folder), named `…{session}<suffix>`.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SessionCleanup {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home_env: Option<String>,
    pub home: String,
    pub directory: String,
    pub file_suffix: String,
}

impl SessionCleanup {
    fn valid(&self) -> bool {
        let relative = |path: &str| {
            !path.is_empty()
                && path.len() <= 64
                && path.split('/').all(|part| {
                    !part.is_empty()
                        && part != ".."
                        && part != "."
                        && part
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
                })
        };
        self.home_env.as_deref().is_none_or(|name| {
            (1..=64).contains(&name.len())
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
        }) && relative(&self.home)
            && relative(&self.directory)
            && self.file_suffix.starts_with("{session}")
            && self.file_suffix.len() <= 32
            && self.file_suffix["{session}".len()..]
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'.')
    }
}

/// Where the agent prints its session ID: a regular expression whose first group is the ID, or
/// a JSON Pointer into one-event-per-line output.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SessionSource {
    pub stream: SessionStream,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pattern: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pointer: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum SessionStream {
    Stdout,
    Stderr,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ProgressPattern {
    /// For agents printing one JSON event per line: the string at this pointer is matched instead
    /// of the whole line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pointer: Option<String>,
    pub pattern: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SettingArgs {
    pub setting: String,
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub otherwise: Option<Vec<String>>,
    /// Schema 14: a boolean setting that must be on for this entry to apply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<String>,
    /// Schema 14: a boolean setting that must be off for this entry to apply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unless: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct StructuredResult {
    pub source: StructuredSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pointer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_pointer: Option<String>,
    /// Schema 19: where the agent's own message is when `error_pointer` says it failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_message_pointer: Option<String>,
    /// Schema 19: messages that mean the creator can fix the failure, such as signing in.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub creator_errors: Vec<CreatorError>,
}

/// A failure message the creator can act on: when the agent's message contains `contains`
/// (ignoring case), the run says what to do instead of reporting a failure.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CreatorError {
    pub contains: String,
    pub reason: CreatorReason,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum CreatorReason {
    SignedOut,
    UsageLimit,
    Offline,
}

impl StructuredRun {
    /// The schema-19 fields: a message pointer needs `errorPointer` and a document on standard
    /// output; each phrase is short plain text.
    fn valid_result_messages(&self, schema_version: u32) -> bool {
        let result = &self.result;
        let declared = result.error_message_pointer.is_some() || !result.creator_errors.is_empty();
        !declared
            || schema_version >= 19
                && result.error_pointer.is_some()
                && result.source != StructuredSource::OutputFile
                && result
                    .error_message_pointer
                    .as_deref()
                    .is_some_and(|value| {
                        value.len() <= 128
                            && value.starts_with('/')
                            && value.split('/').skip(1).all(|part| !part.is_empty())
                    })
                && result.creator_errors.len() <= 16
                && result.creator_errors.iter().all(|error| {
                    (3..=200).contains(&error.contains.chars().count())
                        && !error.contains.chars().any(char::is_control)
                })
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum StructuredSource {
    OutputFile,
    Stdout,
    /// The last line of standard output, for agents that print one JSON event per line.
    StdoutLastLine,
}

impl StructuredRun {
    /// Conditions and the work-folder setting name boolean settings the plugin declares, and
    /// need schema 14.
    fn valid_conditions(&self, manifest: &PluginManifest) -> bool {
        let named = self
            .setting_args
            .iter()
            .flat_map(|entry| [entry.when.as_deref(), entry.unless.as_deref()])
            .chain([self.work_folder_setting.as_deref()])
            .flatten()
            .collect::<Vec<_>>();
        named.is_empty()
            || manifest.schema_version >= 14 && named.iter().all(|id| boolean_setting(manifest, id))
    }

    fn valid(&self) -> bool {
        let has = |placeholder: &str| self.args.iter().any(|arg| arg == placeholder);
        let pointer = |value: &str, allow_root: bool| {
            value.len() <= 128
                && (allow_root && value.is_empty()
                    || value.starts_with('/')
                        && value.split('/').skip(1).all(|part| !part.is_empty()))
        };
        (1..=40).contains(&self.args.len())
            && self
                .args
                .iter()
                .all(|arg| arg.len() <= 512 && !arg.contains('\0'))
            && (has("{schema}") || has("{schemaPath}"))
            && (self.result.source != StructuredSource::OutputFile || has("{outputPath}"))
            && self
                .result
                .pointer
                .as_deref()
                .is_none_or(|value| pointer(value, true))
            && self
                .result
                .error_pointer
                .as_deref()
                .is_none_or(|value| pointer(value, false))
            && self.progress.iter().all(|entry| {
                entry
                    .pointer
                    .as_deref()
                    .is_none_or(|value| pointer(value, false))
            })
            && self.image_input.as_ref().is_none_or(|input| {
                let text = |value: &serde_json::Value| value.to_string();
                input.args.len() <= 8
                    && input
                        .args
                        .iter()
                        .all(|arg| arg.len() <= 128 && !arg.contains('\0'))
                    && input.stdin.is_object()
                    && input.image.is_object()
                    && text(&input.stdin).contains("\"{prompt}\"")
                    && text(&input.stdin).contains("\"{images}\"")
                    && text(&input.image).contains("\"{data}\"")
                    && text(&input.stdin).len() <= 4096
                    && text(&input.image).len() <= 4096
            })
            && self.ephemeral_args.as_ref().is_none_or(|args| {
                (1..=4).contains(&args.len()) && args.iter().all(|arg| arg.len() <= 128)
            })
            && self.resume.as_ref().is_none_or(|resume| {
                let has = |placeholder: &str| resume.args.iter().any(|arg| arg == placeholder);
                (1..=40).contains(&resume.args.len())
                    && resume
                        .args
                        .iter()
                        .all(|arg| arg.len() <= 512 && !arg.contains('\0'))
                    && has("{session}")
                    && (has("{schema}") || has("{schemaPath}"))
                    && (self.result.source != StructuredSource::OutputFile || has("{outputPath}"))
                    && match (&resume.session.pattern, &resume.session.pointer) {
                        (Some(pattern), None) => {
                            pattern.len() <= 256
                                && regex::Regex::new(pattern)
                                    .is_ok_and(|compiled| compiled.captures_len() >= 2)
                        }
                        (None, Some(value)) => pointer(value, false),
                        _ => false,
                    }
                    && resume.cleanup.as_ref().is_none_or(SessionCleanup::valid)
            })
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogPlugin {
    pub bundled: bool,
    /// Whether Arrumo may run it; see `plugin_activation`.
    pub active: bool,
    pub manifest: PluginManifest,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package: Option<PluginPackageInfo>,
    /// The checked SVG the manifest's `icon` names; absent means the default icon.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon_svg: Option<String>,
}

impl PluginManifest {
    pub(crate) fn requests_workspace_context(&self) -> bool {
        self.backend_requests_workspace_context()
            || self.code.as_ref().is_some_and(|code| {
                code.frontend.iter().any(|surface| {
                    surface
                        .permissions
                        .contains(&crate::plugin_schema::PluginPermission::WorkspaceContextRead)
                })
            })
    }

    pub(crate) fn backend_requests_workspace_context(&self) -> bool {
        self.code
            .as_ref()
            .and_then(|code| code.backend.as_ref())
            .is_some_and(|backend| {
                backend
                    .permissions
                    .contains(&crate::plugin_schema::PluginPermission::WorkspaceContextRead)
            })
    }

    /// The help page a setting declares, if the plugin is installed and declares one.
    pub fn setting_help_url(&self, setting_id: &str) -> Option<&str> {
        self.settings
            .iter()
            .flatten()
            .find(|setting| setting.id == setting_id)?
            .help_url
            .as_deref()
    }

    pub(crate) fn parse(bytes: &[u8]) -> Result<Self, Box<dyn Error>> {
        if bytes.len() > MAX_PLUGIN_MANIFEST_BYTES {
            return Err(invalid_manifest("Plugin manifest exceeds 64 KiB").into());
        }
        let manifest: Self = serde_json::from_slice(bytes)?;
        if !SUPPORTED_PLUGIN_MANIFEST_SCHEMAS.contains(&manifest.schema_version) {
            return Err(invalid_manifest("Unsupported plugin manifest schema version").into());
        }
        if !identifier(&manifest.id) || blank(&manifest.name) || blank(&manifest.description) {
            return Err(invalid_manifest("Invalid plugin identity").into());
        }
        if manifest
            .introduction
            .as_ref()
            .is_some_and(|introduction| manifest.schema_version < 8 || !introduction.valid())
        {
            return Err(invalid_manifest("Invalid plugin introduction").into());
        }
        if (manifest.icon.is_some()
            || manifest.translations.is_some()
            || manifest.icon_notice.is_some())
            && manifest.schema_version < 8
            || manifest.icon_notice.as_deref().is_some_and(|notice| {
                notice.trim().is_empty() || notice.chars().count() > 200 || manifest.icon.is_none()
            })
            || manifest
                .icon
                .as_deref()
                .is_some_and(|icon| !crate::plugin_text::valid_icon_path(icon))
        {
            return Err(invalid_manifest("Invalid plugin icon").into());
        }
        if manifest.capabilities.is_empty()
            || manifest.capabilities.iter().any(|(id, capability)| {
                !identifier(id) || blank(&capability.name) || blank(&capability.description)
            })
        {
            return Err(invalid_manifest("Invalid plugin capabilities").into());
        }
        let mut setting_ids = HashSet::new();
        if let Some(settings) = &manifest.settings
            && (manifest.schema_version < 2
                || settings.len() > 64
                || settings.iter().any(|setting| {
                    !identifier(&setting.id)
                        || !setting_ids.insert(&setting.id)
                        || blank(&setting.label)
                        || blank(&setting.description)
                        || setting
                            .help_url
                            .as_deref()
                            .is_some_and(|url| manifest.schema_version < 10 || !valid_help_url(url))
                        || setting.warning.as_deref().is_some_and(|warning| {
                            manifest.schema_version < 14
                                || setting.kind != crate::PluginSettingKind::Boolean
                                || blank(warning)
                                || warning.chars().count() > 300
                        })
                        || setting.hidden_when.as_deref().is_some_and(|other| {
                            manifest.schema_version < 14
                                || other == setting.id
                                || !boolean_setting(&manifest, other)
                        })
                        || setting.suggestions.as_deref().is_some_and(|suggestions| {
                            manifest.schema_version < 15
                                || setting.kind != crate::PluginSettingKind::String
                                || setting.choices.is_some()
                                || suggestions.is_empty()
                                || suggestions.len() > 32
                                || !suggestions.iter().all(|value| plain_value(value))
                        })
                }))
        {
            return Err(invalid_manifest("Invalid or duplicate plugin setting declaration").into());
        }
        if let Some(code) = &manifest.code {
            use crate::plugin_schema::valid_code_path;
            let mut surfaces = HashSet::new();
            if manifest.schema_version < 3
                || (code.backend.is_none() && code.frontend.is_empty())
                || code.backend.as_ref().is_some_and(|entry| {
                    !valid_code_path(&entry.component, ".wasm")
                        || entry.permissions.len() > 1
                        || (manifest.schema_version < 4 && !entry.permissions.is_empty())
                        || entry
                            .sandbox
                            .as_ref()
                            .is_some_and(|sandbox| !sandbox.valid(manifest.schema_version))
                })
                || code.frontend.len() > 16
                || code.frontend.iter().any(|surface| {
                    !identifier(&surface.id)
                        || !surfaces.insert(&surface.id)
                        || surface.permissions.len() > 1
                        || (!surface.permissions.is_empty()
                            && (manifest.schema_version < 5
                                || surface.placement == crate::PluginSurfacePlacement::Settings))
                        || blank(&surface.title)
                        || !valid_code_path(&surface.document, ".html")
                })
            {
                return Err(invalid_manifest("Invalid plugin code declaration").into());
            }
        }
        if let Some(actions) = &manifest.actions {
            let mut ids = HashSet::new();
            if manifest.schema_version < 6
                || manifest
                    .code
                    .as_ref()
                    .is_none_or(|code| code.backend.is_none())
                || actions.is_empty()
                || actions.len() > 64
                || actions.iter().any(|action| {
                    !identifier(&action.id)
                        || !ids.insert(&action.id)
                        || blank(&action.label)
                        || blank(&action.description)
                        || !action.valid_form()
                        || !action.valid_hooks(manifest.settings.as_deref().unwrap_or_default())
                        || (!action.inputs.is_empty()
                            || !action.placements.is_empty()
                            || !action.hooks.is_empty())
                            && manifest.schema_version < 9
                })
            {
                return Err(invalid_manifest("Invalid plugin action declaration").into());
            }
        }
        if let Some(provider) = &manifest.agent_provider
            && (!manifest.capabilities.contains_key("agents")
                || blank(&provider.label)
                || provider.label.chars().count() > 80
                || !provider
                    .setup_url
                    .strip_prefix("https://")
                    .is_some_and(|url| !url.is_empty() && !url.chars().any(char::is_whitespace))
                || provider.setup_url.chars().count() > 2048
                || !identifier(&provider.cli.executable)
                || !(1..=4).contains(&provider.cli.auth_status_args.len())
                || !provider
                    .cli
                    .auth_status_args
                    .iter()
                    .all(|arg| identifier(arg))
                || provider.cli.structured_run.as_ref().is_some_and(|run| {
                    manifest.schema_version < 7
                        || !run.valid()
                        || !run.valid_result_messages(manifest.schema_version)
                        || run.image_input.is_some() && manifest.schema_version < 13
                        || !run.valid_conditions(&manifest)
                })
                || provider
                    .cli
                    .usage_run
                    .as_ref()
                    .is_some_and(|run| manifest.schema_version < 11 || !run.valid())
                || provider
                    .cli
                    .usage_event
                    .as_ref()
                    .is_some_and(|event| manifest.schema_version < 12 || !event.valid())
                || provider
                    .cli
                    .usage_text
                    .as_ref()
                    .is_some_and(|text| manifest.schema_version < 16 || !text.valid())
                || provider.cli.image_run.as_ref().is_some_and(|run| {
                    manifest.schema_version < 7
                        || !run.valid()
                        || !manifest.capabilities.contains_key("image-generation")
                })
                || provider
                    .connect
                    .as_ref()
                    .is_some_and(|connect| manifest.schema_version < 18 || !connect.valid()))
        {
            return Err(invalid_manifest("Invalid plugin agent provider descriptor").into());
        }
        if manifest
            .canvas_renderer
            .as_ref()
            .is_some_and(|canvas| manifest.schema_version < 17 || !canvas.valid())
        {
            return Err(invalid_manifest("Invalid plugin canvas renderer").into());
        }
        if !crate::plugin_text::valid_translations(&manifest) {
            return Err(invalid_manifest("Invalid plugin translations").into());
        }
        Ok(manifest)
    }
}

pub(crate) struct BundledSource {
    manifest: &'static [u8],
    pub transcription: Option<&'static [u8]>,
    pub transcription_timed: Option<&'static [u8]>,
    pub speech_synthesis: Option<&'static [u8]>,
    pub image_generation: Option<&'static [u8]>,
    pub video_generation: Option<&'static [u8]>,
    pub audio_generation: Option<&'static [u8]>,
    pub audio_transform: Option<&'static [u8]>,
    pub dubbing: Option<&'static [u8]>,
    pub usage: Option<&'static [u8]>,
    icon: Option<&'static [u8]>,
    package: Option<&'static [u8]>,
    release: Option<&'static str>,
}

include!(concat!(env!("OUT_DIR"), "/bundled_plugins.rs"));

pub(crate) fn bundled_manifests() -> &'static [PluginManifest] {
    static MANIFESTS: OnceLock<Vec<PluginManifest>> = OnceLock::new();
    MANIFESTS.get_or_init(|| {
        BUNDLED
            .iter()
            .map(|source| {
                PluginManifest::parse(source.manifest).expect("valid bundled plugin manifest")
            })
            .collect()
    })
}

type BundledPackage = (
    &'static PluginManifest,
    &'static [u8],
    &'static PluginPackageInfo,
);

pub(crate) fn bundled_package(id: &str) -> Result<Option<BundledPackage>, &'static str> {
    static PACKAGES: OnceLock<Vec<Result<Option<PluginPackageInfo>, &'static str>>> =
        OnceLock::new();
    let Some(index) = bundled_manifests()
        .iter()
        .position(|manifest| manifest.id == id)
    else {
        return Ok(None);
    };
    let packages = PACKAGES.get_or_init(|| {
        BUNDLED
            .iter()
            .map(|source| {
                source
                    .package
                    .map(|bytes| {
                        use crate::plugin_package::{package_sha256, read_package_manifest};

                        let manifest =
                            read_package_manifest(bytes).or_report("Invalid bundled plugin ZIP")?;
                        let packaged: serde_json::Value = serde_json::from_slice(&manifest)
                            .or_report("Invalid bundled package manifest")?;
                        let checkout: serde_json::Value =
                            serde_json::from_slice(source.manifest)
                                .or_report("Invalid bundled checkout manifest")?;
                        if packaged != checkout {
                            return Err("Bundled package manifest differs from the checkout");
                        }
                        Ok(PluginPackageInfo {
                            sha256: package_sha256(bytes)
                                .or_report("Could not hash bundled package")?,
                            byte_length: bytes.len() as i64,
                            release: source
                                .release
                                .map(serde_json::from_str)
                                .transpose()
                                .or_report("Invalid bundled release provenance")?,
                        })
                    })
                    .transpose()
            })
            .collect()
    });
    match &packages[index] {
        Ok(Some(info)) => Ok(BUNDLED[index]
            .package
            .map(|bytes| (&bundled_manifests()[index], bytes, info))),
        Ok(None) => Ok(None),
        Err(error) => Err(error),
    }
}

impl WorkspaceStore {
    pub(crate) fn plugin_manifest(&self, id: &str) -> Result<PluginManifest, Box<dyn Error>> {
        if let Some(plugin) = bundled_manifests().iter().find(|plugin| plugin.id == id) {
            return Ok(plugin.clone());
        }
        let bytes: Vec<u8> = self.0.query_row(
            "SELECT manifest FROM installed_plugin_manifests WHERE plugin_id = ?1",
            [id],
            |row| row.get(0),
        )?;
        PluginManifest::parse(&bytes)
    }

    pub fn install_plugin_manifest(&self, bytes: &[u8]) -> Result<CatalogPlugin, Box<dyn Error>> {
        self.register_plugin(bytes, None, None)
    }

    pub(crate) fn register_plugin(
        &self,
        bytes: &[u8],
        package: Option<(&PluginPackageInfo, &[u8])>,
        previous: Option<&crate::plugin_registry::InstalledRelease>,
    ) -> Result<CatalogPlugin, Box<dyn Error>> {
        let manifest = PluginManifest::parse(bytes)?;
        if manifest.code.is_some() && package.is_none() {
            return Err(invalid_manifest("Plugins with code require a ZIP package").into());
        }
        if manifest.icon.is_some() && package.is_none() {
            return Err(invalid_manifest("Plugins with an icon require a ZIP package").into());
        }
        let (info, archive) = package.unzip();
        let source = info.and_then(|info| info.release.as_ref());
        if source.is_some_and(|source| source.plugin_id != manifest.id) {
            return Err(
                invalid_manifest("Package plugin ID differs from the registry entry").into(),
            );
        }
        if source.is_some_and(|source| source.manifest_schema_version != manifest.schema_version) {
            return Err(invalid_manifest(
                "Package manifest schema differs from the registry entry",
            )
            .into());
        }
        if bundled_manifests()
            .iter()
            .any(|plugin| plugin.id == manifest.id)
        {
            return Err(invalid_manifest("Plugin ID belongs to a bundled plugin").into());
        }
        let release = source.map(serde_json::to_string).transpose()?;
        if let Some(previous) = previous {
            let changed = self.0.execute(
                "UPDATE installed_plugin_manifests
                 SET manifest = ?2, package_sha256 = ?3, package_bytes = ?4, release_source = ?5
                 WHERE plugin_id = ?1 AND package_sha256 = ?6 AND release_source = ?7",
                rusqlite::params![
                    manifest.id,
                    bytes,
                    info.map(|info| &info.sha256),
                    archive,
                    release,
                    previous.sha256,
                    previous.raw_source
                ],
            )?;
            if changed == 0 {
                return Err(invalid_manifest("Installed plugin changed during update").into());
            }
        } else {
            let added = self.0.execute(
                "INSERT INTO installed_plugin_manifests (plugin_id, manifest, package_sha256, package_bytes, release_source)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(plugin_id) DO NOTHING",
                rusqlite::params![manifest.id, bytes, info.map(|info| &info.sha256), archive, release],
            )?;
            if added == 0 {
                return Err(invalid_manifest("Plugin ID is already installed").into());
            }
            // Files a removed plugin with this ID left behind, if removing them failed then.
            if let Err(error) = self.forget_plugin_files(&manifest.id) {
                self.0.execute(
                    "DELETE FROM installed_plugin_manifests WHERE plugin_id = ?1",
                    [&manifest.id],
                )?;
                return Err(error.into());
            }
        }
        let icon_svg =
            archive.and_then(|bytes| crate::plugin_package::package_icon(bytes, &manifest));
        let active = self
            .plugin_activation()?
            .get(&manifest.id)
            .copied()
            .unwrap_or(false);
        Ok(CatalogPlugin {
            bundled: false,
            active,
            manifest,
            package: info.cloned(),
            icon_svg,
        })
    }

    pub fn plugin_catalog(&self) -> Result<Vec<CatalogPlugin>, Box<dyn Error>> {
        let mut plugins: Vec<_> = bundled_manifests()
            .iter()
            .cloned()
            .zip(BUNDLED)
            .map(|(manifest, source)| {
                let package = bundled_package(&manifest.id)
                    .map_err(io::Error::other)?
                    .map(|(_, _, info)| info.clone());
                let icon_svg = source
                    .icon
                    .and_then(|bytes| std::str::from_utf8(bytes).ok())
                    .filter(|svg| crate::plugin_text::valid_icon(svg))
                    .map(str::to_owned);
                Ok(CatalogPlugin {
                    bundled: true,
                    active: true,
                    manifest,
                    package,
                    icon_svg,
                })
            })
            .collect::<io::Result<_>>()?;
        let mut query = self.0.prepare(
            "SELECT manifest, package_sha256, length(package_bytes), release_source,
                    CASE WHEN json_extract(manifest, '$.icon') IS NOT NULL THEN package_bytes END
             FROM installed_plugin_manifests ORDER BY plugin_id",
        )?;
        let rows = query.query_map([], |row| {
            let manifest = row.get::<_, Vec<u8>>(0)?;
            let sha256 = row.get::<_, Option<String>>(1)?;
            let package = sha256
                .map(|sha256| {
                    Ok::<_, rusqlite::Error>((
                        sha256,
                        row.get::<_, i64>(2)?,
                        row.get::<_, Option<String>>(3)?,
                    ))
                })
                .transpose()?;
            Ok((manifest, package, row.get::<_, Option<Vec<u8>>>(4)?))
        })?;
        for stored in rows {
            let (manifest, package, archive) = stored?;
            let package = package
                .map(|(sha256, byte_length, release)| {
                    Ok::<_, serde_json::Error>(PluginPackageInfo {
                        sha256,
                        byte_length,
                        release: release
                            .as_deref()
                            .map(serde_json::from_str::<RegistryReleaseSource>)
                            .transpose()?,
                    })
                })
                .transpose()?;
            let manifest = PluginManifest::parse(&manifest)?;
            if !bundled_manifests()
                .iter()
                .any(|plugin| plugin.id == manifest.id)
            {
                let icon_svg = archive
                    .as_deref()
                    .and_then(|bytes| crate::plugin_package::package_icon(bytes, &manifest));
                plugins.push(CatalogPlugin {
                    bundled: false,
                    active: false,
                    manifest,
                    package,
                    icon_svg,
                });
            }
        }
        self.mark_active(&mut plugins)?;
        Ok(plugins)
    }

    pub fn remove_reviewed_plugin_package(
        &self,
        id: &str,
        package_sha256: &str,
    ) -> rusqlite::Result<bool> {
        let removed = self.0.execute(
            "DELETE FROM installed_plugin_manifests WHERE plugin_id = ?1 AND package_sha256 = ?2",
            [id, package_sha256],
        )? != 0;
        if removed {
            self.forget_plugin_activation(id)?;
            self.forget_plugin_store(id)?;
            self.forget_removed_plugin_files(id);
        }
        Ok(removed)
    }

    pub fn remove_installed_plugin_manifest(&self, id: &str) -> rusqlite::Result<bool> {
        let removed = self.0.execute(
            "DELETE FROM installed_plugin_manifests WHERE plugin_id = ?1",
            [id],
        )?;
        if removed == 1 {
            self.forget_plugin_activation(id)?;
            self.forget_plugin_store(id)?;
            self.forget_removed_plugin_files(id);
        }
        Ok(removed == 1)
    }
}

fn blank(value: &str) -> bool {
    value.trim().is_empty()
}

fn invalid_manifest(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

pub(crate) fn identifier(value: &str) -> bool {
    value.split('-').enumerate().all(|(index, part)| {
        !part.is_empty()
            && (index > 0 || part.starts_with(|c: char| c.is_ascii_lowercase()))
            && part
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
    })
}

/// An https address without credentials, spaces or fragments, short enough to show.
fn valid_help_url(url: &str) -> bool {
    url.len() <= 512
        && !url.contains(char::is_whitespace)
        && url::Url::parse(url).is_ok_and(|parsed| {
            parsed.scheme() == "https"
                && parsed.host_str().is_some_and(|host| host.contains('.'))
                && parsed.username().is_empty()
                && parsed.password().is_none()
                && parsed.fragment().is_none()
        })
}

/// Whether the manifest declares `id` as a boolean setting.
fn boolean_setting(manifest: &PluginManifest, id: &str) -> bool {
    manifest
        .settings
        .iter()
        .flatten()
        .any(|setting| setting.id == id && setting.kind == crate::PluginSettingKind::Boolean)
}

/// A value a plugin can pass as one command-line word: letters, digits and `._:-`, up to 64.
pub(crate) fn plain_value(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'-'))
}

#[cfg(test)]
mod help_url_tests {
    use super::*;

    fn manifest(schema: u32, help_url: &str) -> Result<PluginManifest, Box<dyn Error>> {
        PluginManifest::parse(
            serde_json::json!({
                "schemaVersion": schema, "id": "keyed", "name": "Keyed", "description": "Uses a key.",
                "capabilities": {"speech": {"name": "Speech", "description": "Speaks."}},
                "settings": [{"id": "api-key", "label": "API key", "description": "The key.",
                    "kind": "secret", "scope": "app", "required": true, "helpUrl": help_url}]
            })
            .to_string()
            .as_bytes(),
        )
    }

    #[test]
    fn help_urls_need_schema_ten_and_a_plain_https_page() {
        let parsed = manifest(10, "https://example.com/keys").expect("valid help URL");
        assert_eq!(
            parsed.setting_help_url("api-key"),
            Some("https://example.com/keys")
        );
        assert_eq!(parsed.setting_help_url("missing"), None);
        for (schema, url) in [
            (9, "https://example.com/keys"),
            (10, "http://example.com/keys"),
            (10, "https://user:pass@example.com/"),
            (10, "https://example.com/keys#top"),
            (10, "https://localhost/keys"),
            (10, "javascript:alert(1)"),
        ] {
            assert!(manifest(schema, url).is_err(), "{schema} {url}");
        }
    }
}

#[cfg(test)]
mod connect_tests {
    use super::*;

    fn manifest(
        schema: u32,
        change: impl FnOnce(&mut serde_json::Value),
    ) -> Result<PluginManifest, Box<dyn Error>> {
        let mut value = serde_json::json!({
            "schemaVersion": schema, "id": "example-agent", "name": "Example agent",
            "description": "An agent provider.",
            "capabilities": {"agents": {"name": "Agent", "description": "Runs editing stages."}},
            "agentProvider": {"label": "Example", "setupUrl": "https://example.com/setup",
                "cli": {"executable": "example", "authStatusArgs": ["auth", "status"]},
                "connect": {
                    "skills": {"homeEnv": "EXAMPLE_HOME", "home": ".example", "directory": "skills"},
                    "mcp": {"add": ["mcp", "add", "{name}", "--", "{program}", "mcp"],
                            "remove": ["mcp", "remove", "{name}"],
                            "get": ["mcp", "get", "{name}"]}}}
        });
        change(&mut value["agentProvider"]["connect"]);
        PluginManifest::parse(value.to_string().as_bytes())
    }

    #[test]
    fn connect_needs_schema_eighteen_and_safe_arguments() {
        let parsed = manifest(18, |_| {}).expect("valid connect block");
        assert!(parsed.agent_provider.unwrap().connect.is_some());
        assert!(manifest(17, |_| {}).is_err());
        let broken: [fn(&mut serde_json::Value); 6] = [
            |c| c["skills"]["directory"] = "../skills".into(),
            |c| c["skills"]["home"] = "/etc".into(),
            |c| c["skills"]["homeEnv"] = "lower".into(),
            |c| c["mcp"]["add"] = serde_json::json!(["mcp", "add", "{name}"]),
            |c| c["mcp"]["get"] = serde_json::json!(["mcp", "get"]),
            |c| c["mcp"]["remove"] = serde_json::json!([]),
        ];
        for change in broken {
            assert!(manifest(18, change).is_err());
        }
    }
}

#[cfg(test)]
mod result_message_tests {
    use super::*;

    fn manifest(
        schema: u32,
        change: impl FnOnce(&mut serde_json::Value),
    ) -> Result<PluginManifest, Box<dyn Error>> {
        let mut value = serde_json::json!({
            "schemaVersion": schema, "id": "example-agent", "name": "Example agent",
            "description": "An agent provider.",
            "capabilities": {"agents": {"name": "Agent", "description": "Runs editing stages."}},
            "agentProvider": {"label": "Example", "setupUrl": "https://example.com/setup",
                "cli": {"executable": "example", "authStatusArgs": ["auth", "status"],
                    "structuredRun": {"args": ["--print", "--schema", "{schema}"],
                        "result": {"source": "stdoutLastLine", "pointer": "/structured_output",
                            "errorPointer": "/is_error", "errorMessagePointer": "/result",
                            "creatorErrors": [{"contains": "Not logged in", "reason": "signedOut"}]}}}}
        });
        change(&mut value["agentProvider"]["cli"]["structuredRun"]["result"]);
        PluginManifest::parse(value.to_string().as_bytes())
    }

    #[test]
    fn failure_messages_need_schema_nineteen_and_an_error_pointer() {
        let parsed = manifest(19, |_| {}).expect("valid failure messages");
        let run = parsed.agent_provider.unwrap().cli.structured_run.unwrap();
        assert_eq!(
            run.result.creator_errors[0].reason,
            CreatorReason::SignedOut
        );
        assert!(manifest(18, |_| {}).is_err());
        assert!(
            manifest(18, |result| {
                result
                    .as_object_mut()
                    .unwrap()
                    .remove("errorMessagePointer");
                result.as_object_mut().unwrap().remove("creatorErrors");
            })
            .is_ok()
        );
        let broken: [fn(&mut serde_json::Value); 6] = [
            |r| {
                r.as_object_mut().unwrap().remove("errorPointer");
            },
            |r| {
                r.as_object_mut().unwrap().remove("errorMessagePointer");
            },
            |r| r["errorMessagePointer"] = "result".into(),
            |r| r["creatorErrors"][0]["contains"] = "no".into(),
            |r| r["creatorErrors"][0]["contains"] = "line\nbreak".into(),
            |r| r["creatorErrors"][0]["reason"] = "bug".into(),
        ];
        for change in broken {
            assert!(manifest(19, change).is_err());
        }
    }
}
