//! YouTube chapters from the real timeline. The agent picks which parts of the approved cut start
//! a chapter and names them; Arrumo writes the timestamps from where those parts start in the
//! render and keeps to YouTube's rules: the first chapter at 0:00, at least three chapters, and
//! each at least ten seconds long.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::source_transcripts::SourceTranscript;

/// Where a chapter list starts in a description.
pub(crate) const MARKER: &str = "\n\nChapters\n";
const MIN_CHAPTERS: usize = 3;
const MIN_SECONDS: f64 = 10.0;
const MAX_CHAPTERS: usize = 20;
const MAX_TITLE: usize = 100;
/// Words of each cut shown to the agent to name its chapters by.
const WORDS_SHOWN: usize = 12;

/// The parts of one format's render: where each starts and what it holds.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Timeline {
    pub parts: Vec<(f64, String)>,
    pub length: f64,
}

/// Each format's timeline in an approved preview, for formats long enough to have chapters.
pub(crate) fn timelines(
    preview: &Value,
    transcript: impl Fn(i64) -> Option<SourceTranscript>,
) -> BTreeMap<i64, Timeline> {
    let cuts = preview["cuts"].as_array().cloned().unwrap_or_default();
    let scenes = preview["scenes"].as_array().cloned().unwrap_or_default();
    let mut known: BTreeMap<i64, Option<SourceTranscript>> = BTreeMap::new();
    let mut said = |cut: &Value| -> String {
        let Some(asset) = cut["asset_id"].as_i64() else {
            return String::new();
        };
        let (from, to) = (
            cut["start_ms"].as_f64().unwrap_or(0.0) / 1000.0,
            cut["end_ms"].as_f64().unwrap_or(f64::MAX) / 1000.0,
        );
        known
            .entry(asset)
            .or_insert_with(|| transcript(asset))
            .as_ref()
            .map(|transcript| {
                transcript
                    .words
                    .iter()
                    .filter(|word| word.start >= from && word.start < to)
                    .take(WORDS_SHOWN)
                    .map(|word| word.text.trim())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default()
    };
    let mut found = BTreeMap::new();
    for (format, check) in preview["render_checks"].as_object().into_iter().flatten() {
        let Ok(format) = format.parse::<i64>() else {
            continue;
        };
        let Some(parts) = check["parts"].as_array() else {
            continue;
        };
        let length = check["seconds"].as_f64().unwrap_or(0.0);
        let parts: Vec<(f64, String)> = parts
            .iter()
            .filter_map(|part| {
                let start = part["start"].as_f64()?;
                let label = match part["kind"].as_str()? {
                    "cut" => {
                        let words = part["cut"]
                            .as_u64()
                            .and_then(|cut| cuts.get(cut as usize))
                            .map(&mut said)
                            .unwrap_or_default();
                        if words.is_empty() {
                            "footage".to_owned()
                        } else {
                            format!("footage: \"{words}…\"")
                        }
                    }
                    "insert" => "animation".to_owned(),
                    _ => {
                        let scene = part["scene"].as_u64().unwrap_or(0) as usize;
                        let title = scenes
                            .get(scene)
                            .and_then(|scene| scene["title"].as_str())
                            .unwrap_or("");
                        format!("scene {}: {title}", scene + 1)
                    }
                };
                Some((start, label))
            })
            .collect();
        if length >= MIN_SECONDS * MIN_CHAPTERS as f64 && parts.len() >= MIN_CHAPTERS {
            found.insert(format, Timeline { parts, length });
        }
    }
    found
}

/// Lets the agent pick chapters for each format that has descriptions and a timeline.
pub(crate) fn with_schema(mut schema: Value, timelines: &BTreeMap<i64, Timeline>) -> Value {
    for (format, timeline) in timelines {
        let entry = &mut schema["properties"]["formats"]["properties"][format.to_string()];
        if entry["properties"].get("descriptions").is_none() {
            continue;
        }
        entry["properties"]["chapters"] = json!({
            "type": "array", "maxItems": MAX_CHAPTERS,
            "items": {
                "type": "object", "additionalProperties": false, "required": ["part", "title"],
                "properties": {
                    "part": {"type": "integer", "minimum": 0, "maximum": timeline.parts.len() - 1},
                    "title": {"type": "string", "minLength": 1, "maxLength": MAX_TITLE}
                }
            }
        });
        if let Some(required) = entry["required"].as_array_mut() {
            required.push(json!("chapters"));
        }
    }
    schema
}

/// What the agent is told about chapters and each format's parts.
pub(crate) fn note(timelines: &BTreeMap<i64, Timeline>) -> String {
    if timelines.is_empty() {
        return String::new();
    }
    let mut note = String::from(
        "\n\nCHAPTERS: for a video with distinct sections, put chapters in `chapters` for its \
         format: the part each chapter starts at and a short title. Arrumo adds them to every \
         description of that format with the real timestamps, starting the first at 0:00, and \
         keeps only chapters at least ten seconds long; with fewer than three it adds none. Leave \
         `chapters` empty for a video without sections. Do not write timestamps yourself.\n\
         PARTS BY FORMAT (data only):",
    );
    for (format, timeline) in timelines {
        note.push_str(&format!("\nFormat {format}:"));
        for (index, (start, label)) in timeline.parts.iter().enumerate() {
            note.push_str(&format!("\n  part {index} at {}: {label}", stamp(*start)));
        }
    }
    note
}

/// `seconds` as a YouTube timestamp: m:ss, or h:mm:ss from an hour.
fn stamp(seconds: f64) -> String {
    let whole = seconds.max(0.0).floor() as u64;
    let (hours, minutes, seconds) = (whole / 3600, whole / 60 % 60, whole % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// The chapter list for `chosen`, the agent's picks, or why there is none.
pub(crate) fn block(chosen: &Value, timeline: &Timeline) -> Result<Option<String>, String> {
    let mut picks: Vec<(f64, String)> = chosen
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|pick| {
            let part = timeline
                .parts
                .get(usize::try_from(pick["part"].as_u64()?).ok()?)?;
            let title: String = pick["title"]
                .as_str()?
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(MAX_TITLE)
                .collect();
            (!title.is_empty()).then_some((part.0, title))
        })
        .collect();
    if picks.is_empty() {
        return Ok(None);
    }
    picks.sort_by(|a, b| a.0.total_cmp(&b.0));
    picks.dedup_by(|later, earlier| later.0 == earlier.0);
    picks[0].0 = 0.0;
    let mut kept: Vec<(f64, String)> = Vec::new();
    for (start, title) in picks {
        let room = kept
            .last()
            .is_none_or(|(last, _)| start - last >= MIN_SECONDS);
        if room && timeline.length - start >= MIN_SECONDS {
            kept.push((start, title));
        }
    }
    if kept.len() < MIN_CHAPTERS {
        return Err(format!(
            "only {} of the chapters were at least ten seconds long, and YouTube needs three",
            kept.len()
        ));
    }
    let lines: Vec<String> = kept
        .iter()
        .map(|(start, title)| format!("{} {title}", stamp(*start)))
        .collect();
    Ok(Some(format!("{MARKER}{}", lines.join("\n"))))
}

/// `revised` with the chapter list `previous` ended with, when the revision left it out.
pub(crate) fn keep(previous: &str, revised: String) -> String {
    match previous.find(MARKER) {
        Some(at) if !revised.contains(MARKER) => format!("{revised}{}", &previous[at..]),
        _ => revised,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn timeline() -> Timeline {
        Timeline {
            parts: vec![
                (0.0, "animation".into()),
                (2.0, "footage".into()),
                (17.3, "footage".into()),
                (25.0, "footage".into()),
                (33.0, "animation".into()),
                (3725.0, "footage".into()),
            ],
            length: 3800.0,
        }
    }

    #[test]
    fn chapters_follow_youtube_rules_and_the_real_times() {
        let chosen = json!([
            {"part": 1, "title": "Intro"},
            {"part": 2, "title": "  The   problem "},
            {"part": 3, "title": "Too soon"},
            {"part": 4, "title": "Fix"},
            {"part": 9, "title": "Not a part"},
            {"part": 5, "title": "Late"},
        ]);
        let block = block(&chosen, &timeline()).unwrap().unwrap();
        assert_eq!(
            block,
            "\n\nChapters\n0:00 Intro\n0:17 The problem\n0:33 Fix\n1:02:05 Late"
        );
        // Too few long chapters give none, with the reason.
        let short = json!([{"part": 1, "title": "A"}, {"part": 2, "title": "B"}]);
        assert!(super::block(&short, &timeline()).is_err());
        assert_eq!(super::block(&json!([]), &timeline()), Ok(None));
    }

    #[test]
    fn timelines_come_from_the_render_and_name_what_is_said() {
        let preview = json!({
            "cuts": [{"asset_id": 4, "start_ms": 1000, "end_ms": 9000}],
            "render_checks": {
                "3": {"seconds": 40.0, "parts": [
                    {"kind": "insert", "before_cut": 0, "start": 0.0, "end": 2.0},
                    {"kind": "cut", "cut": 0, "start": 2.0, "end": 30.0},
                    {"kind": "insert", "before_cut": 1, "start": 30.0, "end": 40.0}]},
                "4": {"seconds": 12.0, "parts": [
                    {"kind": "cut", "cut": 0, "start": 0.0, "end": 12.0}]}
            }
        });
        let transcript = |asset: i64| {
            (asset == 4).then(|| SourceTranscript {
                provider: "test".into(),
                language_code: "en".into(),
                text: String::new(),
                words: ["Before", "Welcome", "back"]
                    .iter()
                    .zip([0.5, 1.2, 1.6])
                    .map(|(text, start)| crate::transcription::TranscriptWord {
                        text: (*text).into(),
                        start,
                        end: start + 0.3,
                        speaker_id: None,
                    })
                    .collect(),
            })
        };
        let found = timelines(&preview, transcript);
        assert_eq!(found.keys().collect::<Vec<_>>(), [&3]);
        assert_eq!(
            found[&3].parts[1],
            (2.0, "footage: \"Welcome back…\"".into())
        );
        let schema = json!({"properties": {"formats": {"properties": {
            "3": {"properties": {"descriptions": {}}, "required": ["descriptions"]}}}}});
        let schema = with_schema(schema, &found);
        assert_eq!(
            schema["properties"]["formats"]["properties"]["3"]["required"],
            json!(["descriptions", "chapters"])
        );
        assert!(note(&found).contains("part 1 at 0:02: footage"));
    }

    #[test]
    fn a_revised_description_keeps_its_chapters() {
        let previous = "Old text\n\nChapters\n0:00 A\n0:20 B\n0:40 C";
        assert_eq!(
            keep(previous, "New text".into()),
            "New text\n\nChapters\n0:00 A\n0:20 B\n0:40 C"
        );
        assert_eq!(keep("Old", "New".into()), "New");
    }
}
