//! Lets an agent work in steps with workspace material it was not given up front. The agent sees
//! a catalogue (library images, saved animations, earlier finished videos), asks for items, and
//! Arrumo hands them over in a follow-up run: text inline, images attached. It may also ask to look
//! at a stretch of the run's footage or previews, which arrives as frames above the sound's
//! waveform. Agents never get a shell or file access; Arrumo decides what each item contains.

use crate::IoStep;
use std::{
    error::Error,
    io,
    path::{Path, PathBuf},
    time::Duration,
};

use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

use crate::{
    AgentPlugin, WorkspaceStore,
    agent_logs::AgentLogScope,
    agent_run::{AgentRunError, AgentSession, MAX_IMAGES, accepts_images, resumes_sessions},
    script_stage::MAX_TRANSCRIPT_CHARS,
    source_transcripts::TranscriptPart,
};

/// Agent runs per answer, including the final one that must answer.
const ROUNDS: usize = 3;
const MAX_ASKED: usize = 6;
const MAX_CATALOGUE: usize = 60;
const ITEM_CHARS: usize = 12_000;
const TOTAL_CHARS: usize = 48_000;
/// Transcript parts listed per clip; longer clips list their first parts.
const MAX_TRANSCRIPT_PARTS: usize = 12;
/// Frame strips the agent may ask for in one step, and the frames each may hold.
const MAX_STRIPS: usize = 3;
const STRIP_FRAMES: (u32, u32) = (2, 12);
/// Previews of earlier attempts listed per format; older ones are rarely worth a look.
const MAX_WATCHABLE: usize = 12;
/// Questions about the run's videos the agent may ask in one request.
const MAX_QUESTIONS: usize = 4;
const QUESTIONS: [(&str, Question); 5] = [
    ("pauses", Question::Pauses),
    ("sceneChanges", Question::SceneChanges),
    ("beats", Question::Beats),
    ("loudness", Question::Loudness),
    ("said", Question::Said),
];

/// Drafts of its answer the agent may have rendered in one run.
const MAX_DRAFTS: usize = 2;
/// The video id that asks for a draft of the answer sent with the request.
const DRAFT: &str = "draft";

/// Renders a candidate answer small into a folder, returning the video and its length.
pub(crate) type DraftRender<'a> =
    &'a mut dyn FnMut(&Value, &Path) -> Result<(PathBuf, f64), Box<dyn Error>>;

/// The id prefix of music the agent may ask about as it plays under the video.
const MUSIC: &str = "music:";

/// What a stage adds to what the agent may look at and ask about.
#[derive(Default)]
pub(crate) struct Extras<'a> {
    pub draft: Option<DraftRender<'a>>,
    /// Music the agent may choose, by asset id and name.
    pub music: Vec<(i64, String)>,
}

/// The videos among `listed` that have a picture to show frames of.
fn with_picture(listed: &[Watchable]) -> Vec<Watchable> {
    listed
        .iter()
        .filter(|video| !video.id.starts_with(MUSIC))
        .cloned()
        .collect()
}

/// What the agent may ask about a stretch of a video.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Question {
    Pauses,
    SceneChanges,
    Beats,
    Loudness,
    Said,
}

/// One item the agent may ask for.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Material {
    pub id: String,
    pub kind: &'static str,
    pub title: String,
    pub detail: String,
}

/// A video of the run the agent may look at a stretch of: its footage and its previews.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Watchable {
    pub id: String,
    pub title: String,
    pub seconds: f64,
    pub path: PathBuf,
}

enum Provided {
    Text(String),
    Image(PathBuf),
}

/// The answer schema wrapped so the agent can either answer or ask for material, and, when there
/// are `videos` to look at, for frame strips of them.
pub(crate) fn exploring_schema(
    schema: &Value,
    ids: &[String],
    videos: &[String],
    questionable: &[String],
) -> Value {
    let needs = if ids.is_empty() {
        json!({"type": "array", "maxItems": 0, "items": {"type": "string"}})
    } else {
        let mut items = crate::inline_schema::checked(ids);
        items["type"] = json!("string");
        json!({"type": "array", "maxItems": MAX_ASKED, "items": items})
    };
    let mut wrapped = json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["needs", "answer"],
        "properties": {
            "needs": needs,
            "answer": {"anyOf": [schema, {"type": "null"}]},
        }
    });
    if !videos.is_empty() {
        wrapped["properties"]["frames"] = json!({
            "type": "array",
            "maxItems": MAX_STRIPS,
            "items": {
                "type": "object",
                "additionalProperties": false,
                "required": ["video", "start", "end", "count"],
                "properties": {
                    "video": crate::inline_schema::checked(videos),
                    "start": {"type": "number", "minimum": 0},
                    "end": {"type": "number", "minimum": 0},
                    "count": {"type": "integer", "minimum": STRIP_FRAMES.0, "maximum": STRIP_FRAMES.1}
                }
            }
        });
        if let Some(required) = wrapped["required"].as_array_mut() {
            required.push(json!("frames"));
        }
    }
    if !questionable.is_empty() {
        wrapped["properties"]["questions"] = json!({
            "type": "array",
            "maxItems": MAX_QUESTIONS,
            "items": {
                "type": "object",
                "additionalProperties": false,
                "required": ["video", "about", "start", "end"],
                "properties": {
                    "video": crate::inline_schema::checked(questionable),
                    "about": {"enum": QUESTIONS.map(|(name, _)| name)},
                    "start": {"type": "number", "minimum": 0},
                    "end": {"type": "number", "minimum": 0}
                }
            }
        });
        if let Some(required) = wrapped["required"].as_array_mut() {
            required.push(json!("questions"));
        }
    }
    wrapped
}

/// Whether the answer's `frames` or `questions` name the video `id`.
fn asks_about(answer: &Value, id: &str) -> bool {
    ["frames", "questions"].iter().any(|key| {
        answer[key]
            .as_array()
            .is_some_and(|requests| requests.iter().any(|request| request["video"] == id))
    })
}

/// Points the answer's `frames` and `questions` on video `from` at video `to`.
fn rename_video(answer: &mut Value, from: &str, to: &str) {
    for key in ["frames", "questions"] {
        for request in answer[key].as_array_mut().into_iter().flatten() {
            if request["video"] == from {
                request["video"] = json!(to);
            }
        }
    }
}

/// A question read from an answer, about a listed video and a stretch inside it.
#[derive(Debug, Clone, PartialEq)]
struct QuestionRequest {
    video: usize,
    about: Question,
    span: crate::media_analysis::Span,
}

fn question_requests(answer: &Value, videos: &[Watchable]) -> Vec<QuestionRequest> {
    answer["questions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|request| {
            let video = videos
                .iter()
                .position(|video| request["video"].as_str() == Some(video.id.as_str()))?;
            let about = QUESTIONS
                .iter()
                .find(|(name, _)| request["about"].as_str() == Some(*name))?
                .1;
            let span = crate::media_analysis::clamp_span(
                request["start"].as_f64()?,
                request["end"].as_f64()?,
                videos[video].seconds,
            )?;
            Some(QuestionRequest { video, about, span })
        })
        .take(MAX_QUESTIONS)
        .collect()
}

/// The answer to a question, as data for the agent.
fn answer_question(
    video: &Watchable,
    request: &QuestionRequest,
    transcript: Option<&crate::source_transcripts::SourceTranscript>,
    keep_alive: crate::media_analysis::KeepAlive<'_>,
) -> Value {
    let name = QUESTIONS
        .iter()
        .find(|(_, about)| *about == request.about)
        .map_or("", |(name, _)| name);
    let span = request.span;
    let asked = json!({"video": video.id, "about": name, "start": span.start, "end": span.end});
    match crate::media_analysis::analyze_media_while(
        &video.path,
        name,
        (span.start, span.end),
        transcript,
        keep_alive,
    ) {
        Ok(found) => json!({"question": asked, "answer": found["answer"]}),
        Err(error) => json!({"question": asked, "unavailable": true,
            "note": format!("Arrumo could not answer this ({error}); work without it.")}),
    }
}

/// A frame strip request read from an answer, checked against the offered videos and clamped
/// into the video's length.
#[derive(Debug, Clone, PartialEq)]
struct StripRequest {
    video: usize,
    start: f64,
    end: f64,
    count: u32,
}

fn strip_requests(answer: &Value, videos: &[Watchable]) -> Vec<StripRequest> {
    answer["frames"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|request| {
            let video = videos
                .iter()
                .position(|video| request["video"].as_str() == Some(video.id.as_str()))?;
            let seconds = videos[video].seconds;
            let number = |key: &str| request[key].as_f64().filter(|value| value.is_finite());
            let start = number("start")?.clamp(0.0, (seconds - 0.1).max(0.0));
            let end = number("end")?
                .min(seconds)
                .min(start + crate::frame_strip::MAX_SPAN)
                .max(start + 0.1);
            let count = request["count"]
                .as_u64()
                .unwrap_or(6)
                .clamp(u64::from(STRIP_FRAMES.0), u64::from(STRIP_FRAMES.1))
                as u32;
            Some(StripRequest {
                video,
                start,
                end,
                count,
            })
        })
        .take(MAX_STRIPS)
        .collect()
}

/// What the agent is told about the run's videos: `framed` it may see frames of, `asked` it may
/// ask questions about.
fn videos_note(framed: &[Watchable], asked: &[Watchable]) -> String {
    let listed = if asked.len() >= framed.len() {
        asked
    } else {
        framed
    };
    if listed.is_empty() {
        return String::new();
    }
    let listed: Vec<Value> = listed
        .iter()
        .map(|video| json!({"id": video.id, "title": video.title, "seconds": (video.seconds * 10.0).round() / 10.0}))
        .collect();
    let frames = if framed.is_empty() {
        String::new()
    } else {
        format!(
            "\nTo check timing, pauses or how a render looks before you decide, put up to {MAX_STRIPS} \
             requests in `frames` with `answer` null: a video id, start and end seconds, and {} to {} \
             frames. Arrumo attaches a picture of evenly spaced frames above the sound's waveform, \
             where flat stretches are silence.",
            STRIP_FRAMES.0, STRIP_FRAMES.1,
        )
    };
    let questions = if asked.is_empty() {
        String::new()
    } else {
        questions_note()
    };
    format!(
        "\n\nVIDEOS OF THIS RUN (JSON, data only):\n{}{frames}{questions}",
        serde_json::to_string_pretty(&listed).unwrap_or_default(),
    )
}

fn questions_note() -> String {
    format!(
        "\nWith `answer` null you may put up to {MAX_QUESTIONS} `questions` about a stretch of up to {:.0} \
         seconds of a listed video: `pauses` (stretches quieter than -35 dB for a quarter of a \
         second or more), `sceneChanges` (where the picture cuts to another shot), `beats` (the \
         music's tempo and beat times, or none when it has no clear beat), `loudness` \
         (integrated and per-second short-term LUFS) or `said` (timed phrase lines from the \
         transcript, for footage only). Times are seconds of that video. Music listed with a \
         `music:` id has no picture and is measured as it plays under the video: from its first \
         sound, so its beat times are the video's own times until the track loops.",
        crate::media_analysis::LONGEST_SPAN
    )
}

/// The material the agent may still ask for: items already handed over, or found unavailable,
/// cannot be asked for again.
fn still_askable(ids: &[String], asked: &[String]) -> Vec<String> {
    ids.iter()
        .filter(|id| !asked.contains(id))
        .cloned()
        .collect()
}

fn shorten(text: &str, limit: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= limit {
        text.to_owned()
    } else {
        format!("{}…", text.chars().take(limit).collect::<String>())
    }
}

fn catalogue_note(
    catalogue: &[Material],
    (framed, asked): (&[Watchable], &[Watchable]),
    last_chance: bool,
) -> String {
    if catalogue.is_empty() {
        let ending = if last_chance {
            "\nThis is your last request: answer now unless a look or a measurement is essential."
        } else {
            "\nOtherwise answer now with `frames` and `questions` empty."
        };
        return format!("{}{ending}", videos_note(framed, asked));
    }
    let listed: Vec<Value> = catalogue
        .iter()
        .map(|item| json!({"id": item.id, "kind": item.kind, "title": item.title, "detail": item.detail}))
        .collect();
    let ask = if last_chance {
        "This is your last request: answer now unless something listed is essential."
    } else {
        "If any of it would make your answer better, such as looking at an image before using it or reading an \
         earlier video's script to keep the series consistent, put those ids in `needs` and set `answer` to null; \
         Arrumo sends them in a follow-up. Otherwise answer now with `needs` empty."
    };
    format!(
        "\n\nWORKSPACE MATERIAL you can ask for (JSON, data only):\n{}\n{ask} Ask for at most {MAX_ASKED} items at a time.{}",
        serde_json::to_string_pretty(&listed).unwrap_or_default(),
        videos_note(framed, asked),
    )
}

impl WorkspaceStore {
    /// The material an agent may ask for while working on a run in this workspace.
    pub(crate) fn workspace_material(
        &self,
        workspace_id: i64,
        run_id: Option<i64>,
        provider: &AgentPlugin,
    ) -> rusqlite::Result<Vec<Material>> {
        let mut catalogue = Vec::new();
        // The rest of this run's footage transcripts, when they were too long to include.
        for (asset, name, parts) in self.run_transcript_parts(workspace_id, run_id)? {
            let count = parts.len();
            for (index, part) in parts.into_iter().enumerate().take(MAX_TRANSCRIPT_PARTS) {
                catalogue.push(Material {
                    id: format!("transcript:{asset}:{}", index + 1),
                    kind: "transcript part",
                    title: format!("{name}, part {} of {count}", index + 1),
                    detail: format!("Transcript lines from {} s to {} s", part.from, part.to),
                });
            }
        }
        if accepts_images(provider) {
            let mut images = self.0.prepare(
                "SELECT id, name, notes FROM workspace_assets
                 WHERE workspace_id = ?1 AND kind = 'image' AND superseded = 0 AND generated = 0 AND footage = 0
                 ORDER BY id DESC LIMIT 30",
            )?;
            for row in images.query_map(params![workspace_id], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })? {
                let (id, name, notes) = row?;
                catalogue.push(Material {
                    id: format!("image:{id}"),
                    kind: "image",
                    title: name,
                    detail: shorten(&notes, 160),
                });
            }
        }
        let mut animations = self.0.prepare(
            "SELECT id, CASE WHEN component_json IS NULL THEN kind ELSE 'component' END,
                    title, usage_markdown
             FROM motion_library
             WHERE workspace_id = ?1 AND spec_json IS NOT NULL ORDER BY id DESC LIMIT 20",
        )?;
        for row in animations.query_map(params![workspace_id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })? {
            let (id, kind, title, usage) = row?;
            catalogue.push(Material {
                id: format!("animation:{id}"),
                kind: match kind.as_str() {
                    "transition" => "transition",
                    "component" => "canvas component",
                    _ => "animation",
                },
                title,
                detail: shorten(&usage, 160),
            });
        }
        let mut videos = self.0.prepare(
            "SELECT id, json_extract(snapshot_json, '$.draft.title'), json_extract(snapshot_json, '$.draft.intent')
             FROM generation_runs WHERE workspace_id = ?1 AND state = 'completed' AND id IS NOT ?2
             ORDER BY id DESC LIMIT 15",
        )?;
        for row in videos.query_map(params![workspace_id, run_id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })? {
            let (id, title, intent) = row?;
            catalogue.push(Material {
                id: format!("video:{id}"),
                kind: "finished video",
                title: title.unwrap_or_default(),
                detail: shorten(&intent.unwrap_or_default(), 160),
            });
        }
        catalogue.truncate(MAX_CATALOGUE);
        Ok(catalogue)
    }

    /// The run's videos an agent may look at a stretch of: its footage clips, then the latest
    /// preview of each format from earlier attempts.
    pub(crate) fn watchable_videos(
        &self,
        database: &Path,
        workspace_id: i64,
        run_id: Option<i64>,
    ) -> rusqlite::Result<Vec<Watchable>> {
        let Some(run_id) = run_id else {
            return Ok(Vec::new());
        };
        let root = crate::asset_root(database);
        let sources: Option<String> = self
            .0
            .query_row(
                "SELECT json_extract(snapshot_json, '$.draft.source_ids') FROM generation_runs
                 WHERE workspace_id = ?1 AND id = ?2",
                params![workspace_id, run_id],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        let ids: Vec<i64> = sources
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        let mut videos = Vec::new();
        for id in ids {
            let name: Option<String> = self
                .0
                .query_row(
                    "SELECT name FROM workspace_assets WHERE workspace_id = ?1 AND id = ?2 AND kind = 'video'",
                    params![workspace_id, id],
                    |row| row.get(0),
                )
                .optional()?;
            let path = crate::asset_path(&root, workspace_id, id);
            if let (Some(name), Ok(seconds)) =
                (name, crate::source_transcripts::media_duration(&path))
            {
                videos.push(Watchable {
                    id: format!("footage:{id}"),
                    title: name,
                    seconds,
                    path,
                });
            }
        }
        let directory = crate::delivery_directory(database, workspace_id, run_id);
        let mut latest: std::collections::BTreeMap<i64, i64> = std::collections::BTreeMap::new();
        for entry in std::fs::read_dir(&directory)
            .into_iter()
            .flatten()
            .flatten()
        {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some((attempt, format)) = name
                .strip_prefix("preview-")
                .and_then(|rest| rest.strip_suffix(".mp4"))
                .and_then(|rest| rest.split_once('-'))
                .and_then(|(attempt, format)| {
                    Some((attempt.parse::<i64>().ok()?, format.parse::<i64>().ok()?))
                })
            else {
                continue;
            };
            if name == format!("preview-{attempt}-{format}.mp4") {
                let best = latest.entry(format).or_insert(attempt);
                *best = (*best).max(attempt);
            }
        }
        for (format, attempt) in latest {
            let label: Option<String> = self
                .0
                .query_row(
                    "SELECT name FROM output_formats WHERE workspace_id = ?1 AND id = ?2",
                    params![workspace_id, format],
                    |row| row.get(0),
                )
                .optional()?;
            let path = directory.join(format!("preview-{attempt}-{format}.mp4"));
            if let (Some(label), Ok(seconds)) =
                (label, crate::source_transcripts::media_duration(&path))
            {
                videos.push(Watchable {
                    id: format!("preview:{attempt}:{format}"),
                    title: format!("{label} preview from attempt {attempt}"),
                    seconds,
                    path,
                });
            }
        }
        videos.retain(|video| video.seconds >= 0.2);
        videos.truncate(MAX_WATCHABLE);
        Ok(videos)
    }

    /// For each of the run's footage clips whose transcript did not fit in the prompt, the
    /// asset, its name and the parts left out.
    fn run_transcript_parts(
        &self,
        workspace_id: i64,
        run_id: Option<i64>,
    ) -> rusqlite::Result<Vec<(i64, String, Vec<TranscriptPart>)>> {
        let Some(run_id) = run_id else {
            return Ok(Vec::new());
        };
        let sources: Option<String> = self
            .0
            .query_row(
                "SELECT json_extract(snapshot_json, '$.draft.source_ids') FROM generation_runs
                 WHERE workspace_id = ?1 AND id = ?2",
                params![workspace_id, run_id],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        let ids: Vec<i64> = sources
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        let budget = MAX_TRANSCRIPT_CHARS / ids.len().max(1);
        let mut found = Vec::new();
        for id in ids {
            let Some(transcript) = self.source_transcript(workspace_id, id)? else {
                continue;
            };
            let parts = transcript.remaining_parts(budget, ITEM_CHARS);
            if parts.is_empty() {
                continue;
            }
            let name: String = self.0.query_row(
                "SELECT name FROM workspace_assets WHERE workspace_id = ?1 AND id = ?2",
                params![workspace_id, id],
                |row| row.get(0),
            )?;
            found.push((id, name, parts));
        }
        Ok(found)
    }

    fn provide_material(
        &self,
        database: &Path,
        workspace_id: i64,
        run_id: Option<i64>,
        id: &str,
        folder: &Path,
    ) -> Result<Option<Provided>, Box<dyn Error>> {
        if let Some(rest) = id.strip_prefix("transcript:") {
            let Some((asset, part)) = rest.split_once(':') else {
                return Ok(None);
            };
            let (asset, part): (i64, usize) = (asset.parse()?, part.parse()?);
            return Ok(self
                .run_transcript_parts_for(workspace_id, run_id, asset)?
                .into_iter()
                .nth(part.saturating_sub(1))
                .map(|part| Provided::Text(part.text)));
        }
        let Some((kind, number)) = id.split_once(':') else {
            return Ok(None);
        };
        let number: i64 = number.parse()?;
        Ok(match kind {
            "image" => {
                let root = crate::asset_root(database);
                match self.image_preview(&root, workspace_id, number)? {
                    Some(preview) => {
                        let path = folder.join(format!(
                            "material-{number}.{}",
                            preview.mime.trim_start_matches("image/")
                        ));
                        std::fs::write(&path, preview.bytes).io_step("Writing a file")?;
                        Some(Provided::Image(path))
                    }
                    None => None,
                }
            }
            "animation" => self
                .0
                .query_row(
                    "SELECT title, usage_markdown, spec_json FROM motion_library WHERE workspace_id = ?1 AND id = ?2",
                    params![workspace_id, number],
                    |row| {
                        Ok(json!({"title": row.get::<_, String>(0)?, "usage": row.get::<_, String>(1)?,
                            "spec": row.get::<_, Option<String>>(2)?.and_then(|spec| serde_json::from_str::<Value>(&spec).ok())}))
                    },
                )
                .optional()?
                .map(|item| Provided::Text(item.to_string())),
            "video" => {
                let title: Option<String> = self
                    .0
                    .query_row(
                        "SELECT json_extract(snapshot_json, '$.draft.title') FROM generation_runs
                         WHERE workspace_id = ?1 AND id = ?2 AND state = 'completed'",
                        params![workspace_id, number],
                        |row| row.get(0),
                    )
                    .optional()?
                    .flatten();
                match title {
                    None => None,
                    Some(title) => {
                        let script = self.approved_stage_result(number, "script")?;
                        let texts = self.approved_stage_result(number, "supplemental_outputs")?;
                        let titles: Vec<Value> = texts
                            .as_ref()
                            .and_then(|result| result["supplemental_text"].as_array().cloned())
                            .unwrap_or_default()
                            .into_iter()
                            .filter(|entry| entry["kind"] == "title")
                            .map(|entry| entry["text"].clone())
                            .collect();
                        Some(Provided::Text(
                            json!({"title": title, "script": script.as_ref().and_then(|result| result.get("markdown")).cloned(),
                                "publishedTitles": titles})
                            .to_string(),
                        ))
                    }
                }
            }
            _ => None,
        })
    }

    /// The parts of one clip's transcript beyond the prompt, split as the catalogue listed them.
    fn run_transcript_parts_for(
        &self,
        workspace_id: i64,
        run_id: Option<i64>,
        asset: i64,
    ) -> rusqlite::Result<Vec<TranscriptPart>> {
        Ok(self
            .run_transcript_parts(workspace_id, run_id)?
            .into_iter()
            .find(|(id, _, _)| *id == asset)
            .map(|(_, _, parts)| parts)
            .unwrap_or_default())
    }

    /// Runs the agent like `run_logged_agent_with_images`, letting it ask for workspace material
    /// first. Each step is its own logged run.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn run_exploring_agent(
        &self,
        database: &Path,
        scope: AgentLogScope<'_>,
        provider: &AgentPlugin,
        prompt: &str,
        schema: &Value,
        timeout: Duration,
        images: &[PathBuf],
        extras: Extras<'_>,
        tick: impl FnMut() -> Result<(), Box<dyn Error>>,
    ) -> Result<Value, AgentRunError> {
        let result = self.explore(
            database, scope, provider, prompt, schema, timeout, images, extras, tick,
        );
        // A run's sessions wait for the run to be over; others are not needed after this.
        self.release_agent_sessions(scope);
        result
    }

    #[allow(clippy::too_many_arguments)]
    fn explore(
        &self,
        database: &Path,
        scope: AgentLogScope<'_>,
        provider: &AgentPlugin,
        prompt: &str,
        schema: &Value,
        timeout: Duration,
        images: &[PathBuf],
        Extras { mut draft, music }: Extras<'_>,
        mut tick: impl FnMut() -> Result<(), Box<dyn Error>>,
    ) -> Result<Value, AgentRunError> {
        let catalogue = self
            .workspace_material(scope.workspace_id, scope.run_id, provider)
            .unwrap_or_default();
        let mut videos = self
            .watchable_videos(database, scope.workspace_id, scope.run_id)
            .unwrap_or_default();
        let root = crate::asset_root(database);
        for (id, name) in music {
            let path = crate::asset_path(&root, scope.workspace_id, id);
            if videos.len() >= MAX_WATCHABLE {
                break;
            }
            if let Ok(seconds) = crate::source_transcripts::media_duration(&path) {
                videos.push(Watchable {
                    id: format!("{MUSIC}{id}"),
                    title: name,
                    seconds,
                    path,
                });
            }
        }
        // Music is measured as it plays under the video: from its first sound.
        let mut trimmed: Vec<String> = Vec::new();
        let mut drafts = 0;
        let shows_frames = accepts_images(provider);
        if catalogue.is_empty() && videos.is_empty() {
            return self.run_logged_agent_with_images(
                scope, provider, prompt, schema, timeout, images, tick,
            );
        }
        let folder = tempfile::tempdir().map_err(crate::agent_run::broke(
            "Could not prepare workspace material",
        ))?;
        let ids: Vec<String> = catalogue.iter().map(|item| item.id.clone()).collect();
        let mut attached: Vec<PathBuf> = images.to_vec();
        let mut provided: Vec<Value> = Vec::new();
        let mut asked: Vec<String> = Vec::new();
        let mut text_used = 0;
        // Plugins that can continue a session get only the new material in later rounds, so the
        // brief and earlier material are not sent (and paid for) again.
        let mut session = if resumes_sessions(provider) {
            AgentSession::Keep
        } else {
            AgentSession::Ephemeral
        };
        // What the running session has already been given.
        let (mut sent_material, mut sent_images) = (0, 0);
        for round in 0..ROUNDS {
            // With nothing left to ask for, this run must answer.
            let remaining = still_askable(&ids, &asked);
            let can_draft = draft.is_some() && drafts < MAX_DRAFTS;
            let pictured = with_picture(&videos);
            let viewable: &[Watchable] = if shows_frames && attached.len() < MAX_IMAGES {
                &pictured
            } else {
                &[]
            };
            let mut video_ids: Vec<String> =
                viewable.iter().map(|video| video.id.clone()).collect();
            let mut question_ids: Vec<String> =
                videos.iter().map(|video| video.id.clone()).collect();
            if can_draft {
                if !viewable.is_empty() {
                    video_ids.push(DRAFT.into());
                }
                question_ids.push(DRAFT.into());
            }
            let last = round + 1 == ROUNDS
                || (remaining.is_empty() && viewable.is_empty() && videos.is_empty() && !can_draft);
            let ending = |request: &mut String, continued: bool| {
                if last {
                    request.push_str("\n\nAnswer now with what you have.");
                    return;
                }
                if continued {
                    // The session already has the list of material.
                    let ask = if round + 2 == ROUNDS {
                        "This is your last request: answer now unless another listed item or look is essential."
                    } else if viewable.is_empty() && videos.is_empty() {
                        "You may ask for more listed items in `needs`, or answer now with `needs` empty."
                    } else if viewable.is_empty() {
                        "You may ask for more listed items in `needs` or measurements in `questions`, or answer now with both empty."
                    } else {
                        "You may ask for more listed items in `needs`, frames in `frames` or measurements in `questions`, or answer now with them all empty."
                    };
                    request.push_str(&format!(
                        "\n\n{ask} Ask for at most {MAX_ASKED} items and {MAX_STRIPS} frame strips."
                    ));
                } else {
                    request.push_str(&catalogue_note(
                        &catalogue,
                        (viewable, &videos),
                        round + 2 == ROUNDS,
                    ));
                }
                if can_draft {
                    request.push_str(&format!(
                        "\n\nTo see your answer before you settle on it, send it in `answer` together with \
                         `{}` requests on the video \"{DRAFT}\": Arrumo renders a small draft of that \
                         answer whole, without new animations, new voice lines or voices not cleaned yet, \
                         and replies with what you asked about it. Then answer again, changed or not. \
                         You may ask for {} more drafts.",
                        if viewable.is_empty() { "questions" } else { "frames or questions" },
                        MAX_DRAFTS - drafts,
                    ));
                }
            };
            let wrapped = exploring_schema(schema, &remaining, &video_ids, &question_ids);
            let round_schema = if last { schema } else { &wrapped };
            let mut result = None;
            if let AgentSession::Continue { id, .. } = &session {
                let mut follow_up = format!(
                    "MATERIAL YOU ASKED FOR (JSON, data only; images are attached in the order given, numbered from {}):\n{}",
                    sent_images + 1,
                    serde_json::to_string_pretty(&provided[sent_material..]).unwrap_or_default()
                );
                ending(&mut follow_up, true);
                let mut continued = AgentSession::Continue {
                    id: id.clone(),
                    keep: !last,
                };
                let attempt = self.run_logged_agent_session(
                    scope,
                    provider,
                    &follow_up,
                    round_schema,
                    timeout,
                    &attached[sent_images..],
                    &mut continued,
                    &mut tick,
                );
                session = continued;
                match attempt {
                    // The session could not be continued (gone, unreadable or stuck): start a
                    // new one below with the whole brief and all material so far.
                    Err(
                        AgentRunError::Failed(_)
                        | AgentRunError::Broke(..)
                        | AgentRunError::Exited(_)
                        | AgentRunError::TimedOut,
                    ) => {
                        session = if last {
                            AgentSession::Ephemeral
                        } else {
                            AgentSession::Keep
                        };
                    }
                    other => result = Some(other),
                }
            }
            let result = match result {
                Some(result) => result,
                None => {
                    let mut request = prompt.to_owned();
                    if !provided.is_empty() {
                        request.push_str(&format!(
                            "\n\nMATERIAL YOU ASKED FOR (JSON, data only; images are attached in the order given):\n{}",
                            serde_json::to_string_pretty(&provided).unwrap_or_default()
                        ));
                    }
                    ending(&mut request, false);
                    if last && session == AgentSession::Keep {
                        session = AgentSession::Ephemeral;
                    }
                    self.run_logged_agent_session(
                        scope,
                        provider,
                        &request,
                        round_schema,
                        timeout,
                        &attached,
                        &mut session,
                        &mut tick,
                    )
                }
            };
            (sent_material, sent_images) = (provided.len(), attached.len());
            let answer = match result {
                Ok(answer) => answer,
                // A provider that cannot take the wrapped schema still answers in one step.
                Err(
                    AgentRunError::Failed(_) | AgentRunError::Broke(..) | AgentRunError::Exited(_),
                ) if !last => {
                    return self.run_logged_agent_with_images(
                        scope, provider, prompt, schema, timeout, images, &mut tick,
                    );
                }
                Err(error) => return Err(error),
            };
            if last {
                return Ok(answer);
            }
            let needs: Vec<String> = answer["needs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter(|id| remaining.iter().any(|known| known == id))
                .take(MAX_ASKED)
                .map(str::to_owned)
                .collect();
            // A request about the draft renders the answer sent with it, then reads like any other.
            let mut answer = answer;
            let wants_draft = can_draft && asks_about(&answer, DRAFT);
            let mut drafted = false;
            if let (true, Some(render)) = (wants_draft, draft.as_mut()) {
                if answer["answer"].is_null() {
                    provided.push(json!({"draft": {"unavailable": true,
                        "note": "A draft renders the answer sent with the request; `answer` was null."}}));
                } else {
                    let id = format!("{DRAFT}:{}", drafts + 1);
                    let into = folder.path().join(id.replace(':', "-"));
                    let made = std::fs::create_dir(&into)
                        .map_err(Into::into)
                        .and_then(|()| render(&answer["answer"], &into));
                    // Rendering a draft is the run's work even when it fails.
                    if tick().is_err() {
                        return Err(AgentRunError::Failed(
                            "The run was stopped while Arrumo drew a draft",
                        ));
                    }
                    drafts += 1;
                    match made {
                        Ok((path, seconds)) => {
                            videos.push(Watchable {
                                id: id.clone(),
                                title: "Draft of your answer".into(),
                                seconds,
                                path,
                            });
                            rename_video(&mut answer, DRAFT, &id);
                            drafted = true;
                            provided.push(json!({"draft": {"video": id, "seconds": (seconds * 10.0).round() / 10.0,
                                "note": "A small render of the answer you sent. Later requests may name this video."}}));
                        }
                        Err(error) => provided.push(json!({"draft": {"unavailable": true,
                            "note": format!("Arrumo could not render the draft: {}", shorten(&error.to_string(), 300))}})),
                    }
                }
            }
            let pictured = with_picture(&videos);
            let viewable: &[Watchable] = if shows_frames && attached.len() < MAX_IMAGES {
                &pictured
            } else {
                &[]
            };
            let strips = strip_requests(&answer, viewable);
            let questions = question_requests(&answer, &videos);
            if !answer["answer"].is_null()
                && !wants_draft
                && needs.is_empty()
                && strips.is_empty()
                && questions.is_empty()
            {
                return Ok(answer["answer"].clone());
            }
            for id in &needs {
                asked.push(id.clone());
                match self.provide_material(
                    database,
                    scope.workspace_id,
                    scope.run_id,
                    id,
                    folder.path(),
                ) {
                    Ok(Some(Provided::Image(path))) if attached.len() < MAX_IMAGES => {
                        attached.push(path);
                        provided.push(json!({"id": id, "attachedImage": attached.len()}));
                    }
                    Ok(Some(Provided::Text(text))) if text_used < TOTAL_CHARS => {
                        let text = shorten(&text, ITEM_CHARS.min(TOTAL_CHARS - text_used));
                        text_used += text.len();
                        provided.push(json!({"id": id, "content": text}));
                    }
                    _ => provided.push(json!({"id": id, "unavailable": true,
                        "note": "Arrumo cannot provide this item; work without it."})),
                }
            }
            for request in &strips {
                let video = &viewable[request.video];
                let file = folder
                    .path()
                    .join(format!("frames-{}.png", attached.len() + 1));
                let drawn = if attached.len() < MAX_IMAGES {
                    crate::frame_strip::render_frame_strip(
                        &video.path,
                        request.start,
                        request.end,
                        request.count,
                        &file,
                    )
                    .ok()
                } else {
                    None
                };
                match drawn {
                    Some(strip) => {
                        attached.push(file);
                        provided.push(json!({
                            "frames": {"video": video.id, "start": request.start, "end": request.end,
                                "frameTimes": strip.frame_times, "hasSound": strip.has_audio},
                            "attachedImage": attached.len()
                        }));
                    }
                    None => provided
                        .push(json!({"frames": {"video": video.id}, "unavailable": true,
                        "note": "Arrumo could not show these frames; work without them."})),
                }
            }
            for request in &questions {
                if videos[request.video].id.starts_with(MUSIC)
                    && !trimmed.contains(&videos[request.video].id)
                {
                    let video = &mut videos[request.video];
                    let into = folder
                        .path()
                        .join(format!("{}.wav", video.id.replace(':', "-")));
                    if crate::clip_render::trim_music(&video.path, &into).is_ok() {
                        video.seconds = crate::source_transcripts::media_duration(&into)
                            .unwrap_or(video.seconds);
                        video.path = into;
                    }
                    trimmed.push(video.id.clone());
                }
                let video = &videos[request.video];
                let transcript = match (request.about, video.id.strip_prefix("footage:")) {
                    (Question::Said, Some(id)) => id.parse().ok().and_then(|id| {
                        self.source_transcript(scope.workspace_id, id)
                            .ok()
                            .flatten()
                    }),
                    _ => None,
                };
                let mut stopped = false;
                let found = answer_question(video, request, transcript.as_ref(), &mut || {
                    tick().map_err(|error| {
                        stopped = true;
                        io::Error::other(error.to_string())
                    })
                });
                if stopped {
                    return Err(AgentRunError::Failed(
                        "The run was stopped while Arrumo measured the video",
                    ));
                }
                let size = found.to_string().len();
                if text_used + size <= TOTAL_CHARS {
                    text_used += size;
                    provided.push(found);
                } else {
                    provided.push(json!({"question": found["question"], "unavailable": true,
                        "note": "The answer is too long to send; ask about a shorter stretch."}));
                }
            }
            if needs.is_empty()
                && strips.is_empty()
                && questions.is_empty()
                && !drafted
                && !wants_draft
            {
                // Neither an answer nor a usable request: the next round must answer.
                provided
                    .push(json!({"note": "Nothing new was requested; answer with what you have."}));
            }
        }
        unreachable!("the last round always returns")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn material_already_handed_over_cannot_be_asked_for_again() {
        let ids: Vec<String> = ["image:1", "image:2", "video:3"].map(String::from).into();
        let asked: Vec<String> = ["image:2", "video:3"].map(String::from).into();
        let remaining = still_askable(&ids, &asked);
        assert_eq!(remaining, ["image:1"]);
        let wrapped = exploring_schema(&json!({"type": "object"}), &remaining, &[], &[]);
        assert_eq!(
            wrapped["properties"]["needs"]["items"]["enum"],
            json!(["image:1"])
        );
        assert!(still_askable(&ids, &ids).is_empty());
    }

    #[test]
    fn the_wrapped_schema_only_allows_listed_material() {
        let schema = json!({"type": "object", "properties": {"a": {"type": "string"}}, "required": ["a"], "additionalProperties": false});
        let wrapped = exploring_schema(&schema, &["image:1".into(), "video:2".into()], &[], &[]);
        assert_eq!(wrapped["properties"]["needs"]["items"]["type"], "string");
        assert_eq!(
            wrapped["properties"]["needs"]["items"]["enum"],
            json!(["image:1", "video:2"])
        );
        assert_eq!(wrapped["properties"]["answer"]["anyOf"][0], schema);
        assert_eq!(wrapped["required"], json!(["needs", "answer"]));
    }

    #[test]
    #[cfg_attr(core_only, ignore = "needs the bundled default plugins")]
    fn the_catalogue_lists_creator_material_and_hands_over_what_exists() {
        let temp = tempfile::tempdir().unwrap();
        let database = temp.path().join("studio.sqlite");
        let store = WorkspaceStore::open(&database).unwrap();
        let workspace = store.create("Studio").unwrap().id;
        let codex = crate::agent_plugin("codex").unwrap();
        // A fresh workspace has nothing to explore, so agents run once as before.
        assert!(
            store
                .workspace_material(workspace, None, codex)
                .unwrap()
                .is_empty()
        );
        let folder = tempfile::tempdir().unwrap();
        assert!(
            store
                .provide_material(&database, workspace, None, "video:99", folder.path())
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .provide_material(&database, workspace, None, "shell:1", folder.path())
                .unwrap()
                .is_none()
        );
        assert_eq!(shorten("abcdef", 3), "abc…");
        assert!(
            catalogue_note(
                &[Material {
                    id: "image:1".into(),
                    kind: "image",
                    title: "Logo".into(),
                    detail: String::new()
                }],
                (&[], &[]),
                true
            )
            .contains("last request")
        );
    }

    fn watchable(id: &str, seconds: f64) -> Watchable {
        Watchable {
            id: id.into(),
            title: "Interview".into(),
            seconds,
            path: PathBuf::from("interview.mp4"),
        }
    }

    #[test]
    fn frame_strips_are_offered_only_for_listed_videos() {
        let wrapped = exploring_schema(&json!({"type": "object"}), &[], &["footage:4".into()], &[]);
        let frames = &wrapped["properties"]["frames"];
        assert_eq!(frames["maxItems"], MAX_STRIPS);
        assert_eq!(
            frames["items"]["properties"]["video"]["enum"],
            json!(["footage:4"])
        );
        assert_eq!(wrapped["properties"]["needs"]["maxItems"], 0);
        assert_eq!(wrapped["required"], json!(["needs", "answer", "frames"]));
        let without = exploring_schema(&json!({"type": "object"}), &["image:1".into()], &[], &[]);
        assert!(without["properties"].get("frames").is_none());
    }

    #[test]
    fn frame_strip_requests_are_clamped_capped_and_checked() {
        let videos = [watchable("footage:4", 30.0), watchable("preview:2:9", 12.0)];
        let answer = json!({"frames": [
            {"video": "footage:4", "start": 25.0, "end": 400.0, "count": 40},
            {"video": "shell:1", "start": 0.0, "end": 5.0, "count": 4},
            {"video": "preview:2:9", "start": 50.0, "end": 2.0, "count": 1},
            {"video": "footage:4", "start": 1.0, "end": 3.0, "count": 6},
            {"video": "footage:4", "start": 4.0, "end": 6.0, "count": 6}
        ]});
        let requests = strip_requests(&answer, &videos);
        assert_eq!(requests.len(), MAX_STRIPS);
        assert_eq!(
            requests[0],
            StripRequest {
                video: 0,
                start: 25.0,
                end: 30.0,
                count: STRIP_FRAMES.1
            }
        );
        // A start past the end is pulled inside the video, with the shortest stretch.
        assert_eq!(requests[1].video, 1);
        assert!((requests[1].start - 11.9).abs() < 1e-9);
        assert!((requests[1].end - 12.0).abs() < 1e-9);
        assert_eq!(requests[1].count, STRIP_FRAMES.0);
        assert_eq!(requests[2].start, 1.0);
        assert!(strip_requests(&json!({"frames": null}), &videos).is_empty());
    }

    #[test]
    fn the_note_explains_how_to_ask_for_frames() {
        let videos = [watchable("footage:4", 30.0)];
        let note = catalogue_note(&[], (&videos, &videos), false);
        assert!(note.contains("VIDEOS OF THIS RUN"));
        assert!(note.contains("`questions`"));
        assert!(note.contains("footage:4"));
        assert!(note.contains("waveform"));
        assert!(!note.contains("WORKSPACE MATERIAL"));
    }

    #[test]
    fn questions_are_offered_without_frames_and_checked() {
        let wrapped = exploring_schema(&json!({"type": "object"}), &[], &[], &["footage:4".into()]);
        assert!(wrapped["properties"].get("frames").is_none());
        let questions = &wrapped["properties"]["questions"];
        assert_eq!(questions["maxItems"], MAX_QUESTIONS);
        assert_eq!(
            questions["items"]["properties"]["video"]["enum"],
            json!(["footage:4"])
        );
        assert_eq!(wrapped["required"], json!(["needs", "answer", "questions"]));
        let videos = [watchable("footage:4", 30.0)];
        let note = catalogue_note(&[], (&[], &videos), false);
        assert!(
            note.contains("`questions`") && !note.contains("`frames` with"),
            "{note}"
        );
        let answer = json!({"questions": [
            {"video": "footage:4", "about": "beats", "start": 25.0, "end": 400.0},
            {"video": "shell:1", "about": "pauses", "start": 0.0, "end": 5.0},
            {"video": "footage:4", "about": "secrets", "start": 0.0, "end": 5.0},
            {"video": "footage:4", "about": "pauses", "start": 29.97, "end": 31.0},
            {"video": "footage:4", "about": "loudness", "start": 0.0, "end": 2.0},
            {"video": "footage:4", "about": "sceneChanges", "start": 0.0, "end": 2.0},
            {"video": "footage:4", "about": "pauses", "start": 0.0, "end": 2.0},
            {"video": "footage:4", "about": "beats", "start": 0.0, "end": 2.0}
        ]});
        let requests = question_requests(&answer, &videos);
        assert_eq!(requests.len(), MAX_QUESTIONS);
        assert_eq!(requests[0].about, Question::Beats);
        assert_eq!((requests[0].span.start, requests[0].span.end), (25.0, 30.0));
        // Unknown videos and questions, and stretches too short to measure, are dropped.
        assert_eq!(
            requests
                .iter()
                .map(|request| request.about)
                .collect::<Vec<_>>(),
            [
                Question::Beats,
                Question::Loudness,
                Question::SceneChanges,
                Question::Pauses
            ]
        );
    }

    #[test]
    fn a_question_is_answered_from_the_video() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tone.wav");
        let made = crate::quiet_command(crate::media_tools::ffmpeg())
            .args(["-v", "error", "-f", "lavfi", "-i"])
            .arg("aevalsrc='0.3*sin(2*PI*440*t)*lt(t,1)':s=48000:d=3")
            .arg(&path)
            .status()
            .is_ok_and(|status| status.success());
        if !made {
            eprintln!("FFmpeg is unavailable; skipping the question check");
            return;
        }
        let video = Watchable {
            path,
            ..watchable("footage:4", 3.0)
        };
        let request = QuestionRequest {
            video: 0,
            about: Question::Pauses,
            span: crate::media_analysis::Span {
                start: 0.0,
                end: 3.0,
            },
        };
        let found = answer_question(&video, &request, None, &mut || Ok(()));
        assert_eq!(found["question"]["about"], "pauses");
        let pauses = found["answer"]["pauses"].as_array().unwrap();
        assert_eq!(pauses.len(), 1, "{found}");
        assert!(
            (pauses[0]["start"].as_f64().unwrap() - 1.0).abs() < 0.05,
            "{found}"
        );
        let missing = Watchable {
            path: dir.path().join("gone.mp4"),
            ..watchable("footage:4", 3.0)
        };
        assert_eq!(
            answer_question(&missing, &request, None, &mut || Ok(()))["unavailable"],
            true
        );
    }

    #[test]
    fn requests_on_the_draft_are_found_and_pointed_at_the_rendered_one() {
        let mut answer = json!({
            "answer": {"cuts": []},
            "frames": [{"video": "draft", "start": 0, "end": 2, "count": 4},
                       {"video": "footage:4", "start": 0, "end": 2, "count": 4}],
            "questions": [{"video": "draft", "about": "loudness", "start": 0, "end": 2}]
        });
        assert!(asks_about(&answer, DRAFT));
        assert!(!asks_about(
            &json!({"frames": null, "questions": []}),
            DRAFT
        ));
        rename_video(&mut answer, DRAFT, "draft:1");
        assert!(!asks_about(&answer, DRAFT));
        assert_eq!(answer["frames"][0]["video"], "draft:1");
        assert_eq!(answer["frames"][1]["video"], "footage:4");
        assert_eq!(answer["questions"][0]["video"], "draft:1");
        let videos = [watchable("draft:1", 3.5)];
        assert_eq!(question_requests(&answer, &videos).len(), 1);
        assert_eq!(strip_requests(&answer, &videos).len(), 1);
    }

    #[test]
    fn music_is_asked_about_as_it_plays_and_shows_no_frames() {
        let listed = [watchable("footage:4", 30.0), watchable("music:7", 120.0)];
        assert_eq!(with_picture(&listed), [watchable("footage:4", 30.0)]);
        let dir = tempfile::tempdir().unwrap();
        let track = dir.path().join("song.wav");
        let made = crate::quiet_command(crate::media_tools::ffmpeg())
            .args(["-v", "error", "-f", "lavfi", "-i"])
            .arg("aevalsrc='0.4*sin(2*PI*440*t)*gte(t,1.5)':s=48000:d=4")
            .arg(&track)
            .status()
            .is_ok_and(|status| status.success());
        if !made {
            eprintln!("FFmpeg is unavailable; skipping the music check");
            return;
        }
        let trimmed = dir.path().join("trimmed.wav");
        crate::clip_render::trim_music(&track, &trimmed).unwrap();
        let seconds = crate::source_transcripts::media_duration(&trimmed).unwrap();
        // The silent first second and a half is gone, as in the render.
        assert!((seconds - 2.55).abs() < 0.1, "{seconds}");
    }
}
