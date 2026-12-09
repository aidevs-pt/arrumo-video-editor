//! Other sound for a footage clip in a preview: its voice cleaned by a provider, or a library
//! audio file such as a re-recorded take, played in sync from the clip's start. The creator asks
//! for it in review notes; the edit records it as `footage_audio` (clip asset → audio asset) and
//! later revisions keep it, so a cleaned voice is made once per clip.

use std::{collections::BTreeMap, error::Error, path::Path};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    WorkspaceStore, asset_path, asset_root, audio_transform::AudioTransform,
    source_transcripts::media_duration,
};

/// How far a replacement's length may differ from its clip before it would drift out of sync.
const MAX_DRIFT_SECONDS: f64 = 0.25;

/// What a preview's footage plays: the replacement audio by clip, the cleaned voices made so far
/// by clip (reused whenever a clip is cleaned again), and what could not be done.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct FootageAudio {
    pub audio: BTreeMap<i64, i64>,
    pub cleaned: BTreeMap<i64, i64>,
    pub problems: Vec<String>,
}

impl FootageAudio {
    /// The choices an earlier cut of this video made.
    pub(crate) fn from_edit(edit: &Value) -> Self {
        let read = |key: &str| -> BTreeMap<i64, i64> {
            edit[key]
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(|(clip, audio)| Some((clip.parse().ok()?, audio.as_i64()?)))
                .collect()
        };
        Self {
            audio: read("footage_audio"),
            cleaned: read("cleaned_voice"),
            problems: Vec::new(),
        }
    }

    pub(crate) fn write_to(&self, edit: &mut Value) {
        let map = |entries: &BTreeMap<i64, i64>| {
            Value::Object(
                entries
                    .iter()
                    .map(|(clip, audio)| (clip.to_string(), json!(audio)))
                    .collect(),
            )
        };
        if let Some(edit) = edit.as_object_mut() {
            edit.remove("footage_audio");
            edit.remove("cleaned_voice");
        }
        if !self.audio.is_empty() {
            edit["footage_audio"] = map(&self.audio);
        }
        if !self.cleaned.is_empty() {
            edit["cleaned_voice"] = map(&self.cleaned);
        }
    }
}

/// Adds `footageAudio` to a preview answer's schema. `audio` lists the library audio a clip may
/// play instead; `clean` says whether a voice-isolation provider is ready.
pub(crate) fn with_footage_audio_schema(
    mut schema: Value,
    sources: &[i64],
    audio: &[i64],
    clean: bool,
) -> Value {
    let mut choices = vec!["original", "asset"];
    if clean {
        choices.push("cleanVoice");
    }
    let mut assets: Vec<Value> = audio.iter().map(|id| json!(id)).collect();
    assets.push(Value::Null);
    schema["properties"]["footageAudio"] = json!({
        "type": "array",
        "maxItems": sources.len(),
        "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["clipId", "sound", "audioAssetId"],
            "properties": {
                "clipId": crate::inline_schema::checked(sources),
                "sound": {"enum": choices},
                "audioAssetId": crate::inline_schema::checked(&assets)
            }
        }
    });
    if let Some(required) = schema["required"].as_array_mut() {
        required.push(json!("footageAudio"));
    }
    schema
}

/// How the agent gives a clip other sound, with what each clip plays now.
pub(crate) fn footage_audio_guide(current: &FootageAudio, audio: &[Value], clean: bool) -> String {
    let now: Vec<Value> = current
        .audio
        .iter()
        .map(|(clip, audio)| {
            json!({"clipId": clip, "audioAssetId": audio,
                   "cleanedVoice": current.cleaned.get(clip) == Some(audio)})
        })
        .collect();
    format!(
        "\n\nEach footage clip plays its own recorded sound. Only when the creator's notes ask for it, give a \
         clip other sound in footageAudio, one entry per clip to change: {clean}\"asset\" plays the library \
         audio audioAssetId instead, in sync from the clip's start, such as a re-recorded take; \"original\" goes \
         back to the recording. audioAssetId is null except for \"asset\". Clips you leave out keep what they \
         play now. Return an empty list when nothing changes.{missing}\nPLAYING INSTEAD OF THE RECORDING NOW \
         (JSON):\n{}\nLIBRARY AUDIO (JSON):\n{}",
        serde_json::to_string(&now).unwrap_or_default(),
        serde_json::to_string(audio).unwrap_or_default(),
        clean = if clean {
            "\"cleanVoice\" keeps only the voice of that clip's recording, removing noise, music and room \
             sound (Arrumo has a provider do it, once per clip); "
        } else {
            ""
        },
        missing = if clean {
            ""
        } else {
            " No voice-cleaning provider is set up: if the notes ask to clean a voice, say in the summary \
             that it needs a voice isolation provider with its key in Settings › Services and keys."
        },
    )
}

/// Applies the agent's `footageAudio` to what the previous cut played; `clean` handles each
/// clip whose voice it asks to clean.
fn apply_footage_audio(
    answer: &Value,
    previous: FootageAudio,
    clips: &[(i64, f64, String)],
    audio: &[i64],
    mut clean: impl FnMut(&mut FootageAudio, (i64, f64, &str)) -> Result<(), Box<dyn Error>>,
) -> Result<FootageAudio, Box<dyn Error>> {
    let mut chosen = previous;
    chosen.problems.clear();
    chosen
        .audio
        .retain(|clip, _| clips.iter().any(|(id, _, _)| id == clip));
    for entry in answer["footageAudio"].as_array().into_iter().flatten() {
        let Some(&(clip, seconds, ref name)) = entry["clipId"]
            .as_i64()
            .and_then(|clip| clips.iter().find(|(id, _, _)| *id == clip))
        else {
            continue;
        };
        match entry["sound"].as_str() {
            Some("original") => {
                chosen.audio.remove(&clip);
            }
            Some("asset") => {
                if let Some(id) = entry["audioAssetId"]
                    .as_i64()
                    .filter(|id| audio.contains(id))
                {
                    chosen.audio.insert(clip, id);
                }
            }
            Some("cleanVoice") => clean(&mut chosen, (clip, seconds, name))?,
            _ => {}
        }
    }
    Ok(chosen)
}

/// `footageAudio` for a draft: voices already cleaned are used, and no new cleaning is paid for.
pub(crate) fn draft_footage_audio(
    answer: &Value,
    previous: FootageAudio,
    clips: &[(i64, f64, String)],
    audio: &[i64],
    cleaned: impl Fn(i64) -> bool,
) -> FootageAudio {
    apply_footage_audio(answer, previous, clips, audio, |chosen, (clip, _, _)| {
        if let Some(id) = chosen.cleaned.get(&clip).copied().filter(|id| cleaned(*id)) {
            chosen.audio.insert(clip, id);
        }
        Ok(())
    })
    .unwrap_or_default()
}

impl WorkspaceStore {
    /// Applies the agent's `footageAudio` to what the previous cut played, cleaning voices it
    /// asks for. Saved per revision round, so a retried revision doesn't pay for them again.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn choose_footage_audio(
        &self,
        database: &Path,
        (workspace_id, run_id, attempt): (i64, i64, i64),
        round: usize,
        answer: &Value,
        previous: FootageAudio,
        clips: &[(i64, f64, String)],
        audio: &[i64],
    ) -> Result<FootageAudio, Box<dyn Error>> {
        if let Some(saved) = self.saved_order(workspace_id, run_id, "footage_audio", round)? {
            return Ok(saved);
        }
        let root = asset_root(database);
        let chosen = apply_footage_audio(
            answer,
            previous,
            clips,
            audio,
            |chosen, (clip, seconds, name)| {
                let reused = chosen
                    .cleaned
                    .get(&clip)
                    .copied()
                    .filter(|id| asset_path(&root, workspace_id, *id).is_file());
                let made = match reused {
                    Some(id) => Ok(id),
                    None => {
                        let keeper = crate::lease_keeper::LeaseKeeper::start(
                            database,
                            workspace_id,
                            run_id,
                            attempt,
                        );
                        let made = self.clean_voice(database, workspace_id, clip, seconds);
                        if !keeper.finish() {
                            return Err(std::io::Error::other(
                                "The run stopped while a voice was being cleaned",
                            )
                            .into());
                        }
                        made
                    }
                };
                match made {
                    Ok(id) => {
                        chosen.cleaned.insert(clip, id);
                        chosen.audio.insert(clip, id);
                    }
                    Err(error) => {
                        if !crate::telemetry::is_needs_setup(&*error) {
                            crate::report_failure_with(
                                "footage_audio",
                                &"A clip's voice could not be cleaned",
                                &[("cause", &crate::error_chain(&*error))],
                            );
                        }
                        chosen.problems.push(format!(
                        "I could not clean the voice in {name} ({error}), so it keeps its sound."
                    ));
                    }
                }
                Ok(())
            },
        )?;
        self.save_order(
            workspace_id,
            run_id,
            attempt,
            "footage_audio",
            round,
            &chosen,
        )?;
        Ok(chosen)
    }

    /// Has the voice-isolation provider clean the clip's voice, and checks it still lines up.
    fn clean_voice(
        &self,
        database: &Path,
        workspace_id: i64,
        clip: i64,
        seconds: f64,
    ) -> Result<i64, Box<dyn Error>> {
        let (id, _) = self.transform_audio_asset(
            database,
            workspace_id,
            clip,
            AudioTransform::VoiceIsolation,
            None,
            None,
        )?;
        let cleaned = media_duration(&asset_path(&asset_root(database), workspace_id, id))?;
        if (cleaned - seconds).abs() > MAX_DRIFT_SECONDS {
            return Err(std::io::Error::other(format!(
                "the cleaned voice runs {cleaned:.1} s against the clip's {seconds:.1} s, so it would drift"
            ))
            .into());
        }
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_round_trip_through_the_edit() {
        let mut edit = json!({"cuts": []});
        let audio = FootageAudio {
            audio: BTreeMap::from([(3, 9), (4, 12)]),
            cleaned: BTreeMap::from([(3, 9)]),
            problems: vec![],
        };
        audio.write_to(&mut edit);
        assert_eq!(edit["footage_audio"], json!({"3": 9, "4": 12}));
        assert_eq!(FootageAudio::from_edit(&edit), audio);
        assert_eq!(
            crate::clip_render::footage_audio(&edit),
            BTreeMap::from([(3, 9), (4, 12)])
        );
        FootageAudio::default().write_to(&mut edit);
        assert!(edit.get("footage_audio").is_none());
    }

    #[test]
    fn cleaning_is_offered_only_with_a_provider() {
        let schema = json!({"type": "object", "required": ["summary"], "properties": {}});
        let without = with_footage_audio_schema(schema.clone(), &[1, 2], &[7], false);
        assert_eq!(
            without["properties"]["footageAudio"]["items"]["properties"]["sound"]["enum"],
            json!(["original", "asset"])
        );
        let with = with_footage_audio_schema(schema, &[1, 2], &[7], true);
        assert!(
            with["properties"]["footageAudio"]["items"]["properties"]["sound"]["enum"]
                .as_array()
                .unwrap()
                .contains(&json!("cleanVoice"))
        );
        assert!(
            footage_audio_guide(&FootageAudio::default(), &[], false)
                .contains("needs a voice isolation provider")
        );
    }
}
