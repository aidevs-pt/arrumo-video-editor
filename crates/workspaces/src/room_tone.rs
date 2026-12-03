//! Room tone: the quiet sound of the place the footage was recorded, laid under the animations
//! inserted between cuts so the sound never drops to digital silence there. Arrumo loops the
//! longest pause it hears in the footage; an edit turns it on with `room_tone`.

use std::{io, path::Path};

use serde_json::{Value, json};

use crate::media_analysis::{KeepAlive, Span};

/// The shortest pause worth looping, in seconds.
const SHORTEST: f64 = 0.4;
/// The most of a pause that is looped, in seconds.
const LONGEST: f64 = 2.0;
/// Kept off each end of the pause, where the speech around it may still ring.
const MARGIN: f64 = 0.05;

pub(crate) const GUIDE: &str = "\n\nROOM TONE: set `roomTone` to true when animations sit between \
     cuts of speech and no music plays under them, so the place's own quiet sound carries on under \
     them instead of digital silence. Leave it false when the notes ask for silence.";

pub(crate) fn with_schema(mut schema: Value) -> Value {
    schema["properties"]["roomTone"] = json!({"type": "boolean"});
    if let Some(required) = schema["required"].as_array_mut() {
        required.push(json!("roomTone"));
    }
    schema
}

pub(crate) fn place(edit: &mut Value, answer: &Value) {
    if answer["roomTone"] == true {
        edit["room_tone"] = json!(true);
    }
}

pub(crate) fn read(edit: &Value) -> bool {
    edit["room_tone"] == true
}

/// The stretch of `path` to loop as room tone: the middle of its longest pause, if it has one
/// long enough.
pub(crate) fn quietest_stretch(path: &Path, keep_alive: KeepAlive<'_>) -> io::Result<Option<Span>> {
    let length = crate::source_transcripts::media_duration(path)?;
    let Some(span) = crate::media_analysis::clamp_span(0.0, length, length) else {
        return Ok(None);
    };
    let pauses = crate::media_analysis::pauses(path, span, keep_alive)?;
    Ok(pauses
        .into_iter()
        .map(|pause| Span {
            start: pause.start + MARGIN,
            end: pause.end - MARGIN,
        })
        .filter(|pause| pause.end - pause.start >= SHORTEST)
        .max_by(|a, b| (a.end - a.start).total_cmp(&(b.end - b.start)))
        .map(|pause| {
            let middle = (pause.start + pause.end) / 2.0;
            let half = ((pause.end - pause.start) / 2.0).min(LONGEST / 2.0);
            Span {
                start: middle - half,
                end: middle + half,
            }
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_longest_pause_is_chosen_and_trimmed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("talk.wav");
        // Speech-like tone with a 0.3 s gap at 1 s and a 3 s gap at 3 s.
        let made = crate::quiet_command(crate::media_tools::ffmpeg())
            .args(["-v", "error", "-f", "lavfi", "-i"])
            .arg("aevalsrc='0.3*sin(2*PI*300*t)*not(between(t,1,1.3))*not(between(t,3,6))':s=48000:d=8")
            .arg(&path)
            .status()
            .is_ok_and(|status| status.success());
        if !made {
            eprintln!("FFmpeg is unavailable; skipping the room tone check");
            return;
        }
        let stretch = quietest_stretch(&path, &mut || Ok(())).unwrap().unwrap();
        assert!(
            (stretch.end - stretch.start - LONGEST).abs() < 0.01,
            "{stretch:?}"
        );
        assert!(stretch.start > 3.0 && stretch.end < 6.0, "{stretch:?}");
        let mut edit = json!({});
        place(&mut edit, &json!({"roomTone": false}));
        assert!(!read(&edit));
        place(&mut edit, &json!({"roomTone": true}));
        assert!(read(&edit));
    }
}
