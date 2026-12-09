//! Sound placed anywhere on a video's timeline: music under one stretch, such as an end screen
//! alone, several tracks at once, and effects on an animation or near the end. Each sound is
//! anchored to a part of the video (its start or end, a cut, a full-screen animation or a
//! storyboard scene) rather than to a time, so it follows that part when cuts change or a format
//! cuts the video its own way.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{io, path::PathBuf};

use crate::clip_render::{PartKind, RenderedPart};

/// The part of the video an anchor names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Of {
    Video,
    Cut,
    Insert,
    Scene,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Edge {
    Start,
    End,
}

/// A point on the timeline: the start or end of a part, moved by `offset_ms`.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize)]
pub(crate) struct Anchor {
    pub of: Of,
    #[serde(default)]
    pub index: usize,
    pub edge: Edge,
    #[serde(default)]
    pub offset_ms: i64,
}

/// How a placed sound is levelled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Role {
    /// Music kept well below speech, lowered further while anyone speaks.
    BackgroundMusic,
    /// Music that carries the video, nearer the voice's level.
    FeaturedMusic,
    /// A sound effect, about 8 dB below its own level, played once.
    Effect,
}

impl Role {
    fn music(self) -> bool {
        self != Self::Effect
    }
}

/// One sound an edit places, as the edit stores it.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub(crate) struct PlacedSound {
    pub asset_id: i64,
    pub role: Role,
    pub from: Anchor,
    /// Where the sound stops; music otherwise plays to the end of the video, and an effect to its
    /// own end.
    pub to: Option<Anchor>,
    pub fade_in_ms: Option<u32>,
    pub fade_out_ms: Option<u32>,
    /// Decibels added to the sound's level.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume_db: Option<i8>,
    /// Whether music gives way under speech; it does unless this is false.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duck: Option<bool>,
    /// Decibels added at points on the timeline, ramping in between: a swell or a dip.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub levels: Vec<Level>,
}

/// A change of a placed sound's level at a point on the timeline.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize)]
pub(crate) struct Level {
    pub at: Anchor,
    pub db: i8,
}

/// The longest fade or offset an edit may ask for, in milliseconds.
const MAX_MS: i64 = 3_600_000;
/// The quietest and loudest a sound's level may be moved, in decibels.
const DB_RANGE: std::ops::RangeInclusive<i8> = -40..=10;
/// The most level points one sound may have.
const MAX_LEVELS: usize = 8;

/// The sounds an edit places, checked for shape. Which parts exist is only known per format, so
/// an anchor to a missing part leaves its sound out of that format.
pub(crate) fn read(edit: &Value) -> io::Result<Vec<PlacedSound>> {
    let Some(entries) = edit.get("soundtrack") else {
        return Ok(Vec::new());
    };
    let sounds: Vec<PlacedSound> = serde_json::from_value(entries.clone()).map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("The edit's soundtrack is not valid: {error}"),
        )
    })?;
    for sound in &sounds {
        let levels = sound.levels.iter().map(|level| &level.at);
        let anchors = std::iter::once(&sound.from).chain(&sound.to).chain(levels);
        if anchors
            .into_iter()
            .any(|anchor| anchor.offset_ms.abs() > MAX_MS)
            || [sound.fade_in_ms, sound.fade_out_ms]
                .into_iter()
                .flatten()
                .any(|fade| i64::from(fade) > MAX_MS)
            || sound.levels.len() > MAX_LEVELS
            || sound
                .volume_db
                .into_iter()
                .chain(sound.levels.iter().map(|level| level.db))
                .any(|db| !DB_RANGE.contains(&db))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "A sound in the edit's soundtrack is placed out of range",
            ));
        }
    }
    Ok(sounds)
}

/// Footage and the range of it a cut plays, in milliseconds.
pub(crate) type Footage = (i64, u32, u32);

/// The parts of one format's video, to place anchors on.
pub(crate) struct Layout<'a> {
    pub parts: &'a [RenderedPart],
    /// The `before_cut` of each inserted animation, in the edit's order.
    pub inserts: &'a [usize],
    /// The edit's cuts, which anchors name.
    pub cuts: &'a [Footage],
    /// The cuts this format plays, which may differ from the edit's, such as a portrait cut's.
    pub clips: &'a [Footage],
}

impl Layout<'_> {
    fn duration(&self) -> f64 {
        self.parts.last().map_or(0.0, |part| part.end)
    }

    /// Where the edit's cut `index` plays in this format: in the same cut when the format keeps
    /// it, or else in the format's cut of the same footage that holds the cut's start.
    fn cut(&self, index: usize) -> Option<(f64, f64)> {
        let &(asset, start, end) = self.cuts.get(index)?;
        let holds = |&(clip, from, to): &Footage| {
            (clip == asset && (from..to).contains(&start)).then_some(from)
        };
        let (clip, from) = self
            .clips
            .get(index)
            .and_then(|clip| holds(clip).map(|from| (index, from)))
            .or_else(|| {
                self.clips
                    .iter()
                    .enumerate()
                    .find_map(|(at, clip)| holds(clip).map(|from| (at, from)))
            })?;
        let part = self
            .parts
            .iter()
            .find(|part| part.kind == PartKind::Cut(clip))?;
        // The edit's own cut spans its whole part, however fast it plays.
        if clip == index && self.clips.get(index) == self.cuts.get(index) {
            return Some((part.start, part.end));
        }
        Some((
            part.start + f64::from(start - from) / 1000.0,
            (part.start + f64::from(end.saturating_sub(from)) / 1000.0).min(part.end),
        ))
    }

    /// Seconds into the video an anchor falls, if the part it names plays in this format.
    pub(crate) fn seconds(&self, anchor: &Anchor) -> Option<f64> {
        let span = match anchor.of {
            Of::Video => Some((0.0, self.duration())),
            Of::Cut => self.cut(anchor.index),
            Of::Scene => self
                .parts
                .iter()
                .find(|part| part.kind == PartKind::Scene(anchor.index))
                .map(|part| (part.start, part.end)),
            Of::Insert => {
                let before = *self.inserts.get(anchor.index)?;
                let number = self.inserts[..anchor.index]
                    .iter()
                    .filter(|&&other| other == before)
                    .count();
                self.parts
                    .iter()
                    .filter(|part| part.kind == PartKind::Insert { before_cut: before })
                    .nth(number)
                    .map(|part| (part.start, part.end))
            }
        }?;
        let at = match anchor.edge {
            Edge::Start => span.0,
            Edge::End => span.1,
        };
        Some((at + anchor.offset_ms as f64 / 1000.0).clamp(0.0, self.duration()))
    }
}

/// A placed sound with its times in one format's video.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Laid {
    pub path: PathBuf,
    pub role: Role,
    pub start: f64,
    /// When it stops; `None` plays an effect to its own end.
    pub end: Option<f64>,
    pub fade_in: f64,
    pub fade_out: f64,
    pub volume_db: f64,
    pub duck: bool,
    /// Decibels added at moments of the video, in order.
    pub levels: Vec<(f64, f64)>,
}

/// Places each sound on this format's layout. A sound whose part is missing here, or that would
/// last no time, is left out.
pub(crate) fn lay(sounds: &[(PlacedSound, PathBuf)], layout: &Layout<'_>) -> Vec<Laid> {
    let duration = layout.duration();
    sounds
        .iter()
        .filter_map(|(sound, path)| {
            let start = layout.seconds(&sound.from)?;
            let end = match &sound.to {
                Some(to) => Some(layout.seconds(to)?),
                None if sound.role.music() => Some(duration),
                None => None,
            };
            if end.is_some_and(|end| end - start < 0.1) || duration - start < 0.1 {
                return None;
            }
            let length = end.unwrap_or(duration) - start;
            let seconds = |ms: Option<u32>, default: f64| {
                ms.map_or(default, |ms| f64::from(ms) / 1000.0)
                    .min(length / 2.0)
            };
            let music = sound.role.music();
            let mut levels: Vec<(f64, f64)> = sound
                .levels
                .iter()
                .filter_map(|level| Some((layout.seconds(&level.at)?, f64::from(level.db))))
                .collect();
            levels.sort_by(|one, other| one.0.total_cmp(&other.0));
            Some(Laid {
                path: path.clone(),
                role: sound.role,
                start,
                end,
                // Music slides in unless it opens the video, and always eases out.
                fade_in: seconds(
                    sound.fade_in_ms,
                    if music && start > 0.05 { 0.5 } else { 0.0 },
                ),
                fade_out: seconds(
                    sound.fade_out_ms,
                    if music {
                        1.5
                    } else if end.is_some() {
                        0.05
                    } else {
                        0.0
                    },
                ),
                volume_db: sound.volume_db.map_or(0.0, f64::from),
                duck: music && sound.duck != Some(false),
                levels,
            })
        })
        .collect()
}

/// A gain in decibels that ramps between `levels`, as an FFmpeg expression of the time `t`.
fn envelope(levels: &[(f64, f64)]) -> String {
    let mut expression = format!("{:.2}", levels.last().map_or(0.0, |level| level.1));
    for pair in levels.windows(2).rev() {
        let ((from, low), (to, high)) = (pair[0], pair[1]);
        let ramp = if to - from > 0.001 {
            format!(
                "{low:.2}+({:.2})*(t-{from:.3})/{:.3}",
                high - low,
                to - from
            )
        } else {
            format!("{high:.2}")
        };
        expression = format!("if(lt(t,{to:.3}),{ramp},{expression})");
    }
    if let Some((first, db)) = levels.first() {
        expression = format!("if(lt(t,{first:.3}),{db:.2},{expression})");
    }
    format!("volume='pow(10,({expression})/20)':eval=frame")
}

/// The `filter_complex` that lays `sounds` (inputs `1..`, music looped) over input 0, a video
/// already mastered, into `[audio]` its length. Music is ducked under the video's own sound.
pub(crate) fn mix_graph(sounds: &[Laid]) -> String {
    let stereo = "aformat=sample_rates=48000:channel_layouts=stereo";
    let mut graph = String::new();
    let (mut music, mut effects) = (Vec::new(), Vec::new());
    for (index, sound) in sounds.iter().enumerate() {
        let level = match sound.role {
            Role::BackgroundMusic => "loudnorm=I=-30:TP=-9:LRA=7,aresample=48000",
            Role::FeaturedMusic => "loudnorm=I=-19:TP=-3:LRA=9,aresample=48000",
            Role::Effect => "volume=-8dB",
        };
        let mut chain = format!("[{}:a:0]{stereo}", index + 1);
        if let Some(end) = sound.end {
            chain.push_str(&format!(
                ",atrim=duration={:.3},asetpts=PTS-STARTPTS",
                end - sound.start
            ));
        }
        chain.push_str(&format!(",{level},{stereo}"));
        if sound.volume_db.abs() > 0.01 {
            chain.push_str(&format!(",volume={:.1}dB", sound.volume_db));
        }
        if sound.fade_in > 0.0 {
            chain.push_str(&format!(",afade=t=in:d={:.3}", sound.fade_in));
        }
        if let (Some(end), true) = (sound.end, sound.fade_out > 0.0) {
            chain.push_str(&format!(
                ",afade=t=out:st={:.3}:d={:.3}",
                (end - sound.start - sound.fade_out).max(0.0),
                sound.fade_out
            ));
        }
        let delay = (sound.start * 1000.0).round() as u64;
        chain.push_str(&format!(",adelay=delays={delay}:all=1"));
        if !sound.levels.is_empty() {
            chain.push_str(&format!(",{}", envelope(&sound.levels)));
        }
        chain.push_str(&format!("[s{index}];"));
        graph.push_str(&chain);
        // Music that does not give way under speech joins the mix as an effect does.
        if sound.duck {
            music.push(format!("[s{index}]"));
        } else {
            effects.push(format!("[s{index}]"));
        }
    }
    let mut inputs = Vec::new();
    if music.is_empty() {
        graph.push_str(&format!("[0:a:0]{stereo}[speech];"));
    } else {
        // The bed is padded so the compressor runs to the end of the key, the video's own sound.
        graph.push_str(&format!(
            "[0:a:0]{stereo},asplit=2[speech][key];\
             {}amix=inputs={}:normalize=0:duration=longest,apad[bed];\
             [bed][key]sidechaincompress=threshold=0.03:ratio=4:attack=150:release=1500:knee=6[ducked];",
            music.concat(),
            music.len()
        ));
        inputs.push("[ducked]".to_owned());
    }
    inputs.insert(0, "[speech]".to_owned());
    inputs.extend(effects);
    graph.push_str(&format!(
        "{}amix=inputs={}:normalize=0:duration=first,alimiter=limit=0.84:level=false,aresample=48000[audio]",
        inputs.concat(),
        inputs.len()
    ));
    graph
}

/// The parts a footage edit's sounds may name, and a storyboard's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Parts {
    Footage,
    Storyboard,
}

/// The schema of a point on the timeline as the agent names it.
pub(crate) fn anchor_schema(parts: Parts) -> Value {
    let of = match parts {
        Parts::Footage => json!(["video", "cut", "animation"]),
        Parts::Storyboard => json!(["video", "scene"]),
    };
    json!({
        "type": "object", "additionalProperties": false,
        "required": ["of", "index", "edge", "offsetSeconds"],
        "properties": {
            "of": {"enum": of},
            "index": {"type": ["integer", "null"], "minimum": 0},
            "edge": {"enum": ["start", "end"]},
            "offsetSeconds": {"type": "number", "minimum": -3600, "maximum": 3600},
        },
    })
}

/// A point the agent named, in the edit's numbers: `cuts` maps the agent's cut numbers to the
/// edit's (dropped cuts are missing), and `inserts` and `scenes` its insert and scene numbers.
pub(crate) fn anchor_from_answer(
    value: &Value,
    cuts: &[usize],
    inserts: &[Option<usize>],
    scenes: &[Option<usize>],
) -> Option<Value> {
    let index = value["index"].as_u64().map(|index| index as usize);
    let (of, index) = match value["of"].as_str()? {
        "video" => ("video", 0),
        "cut" => (
            "cut",
            cuts.iter().position(|&origin| Some(origin) == index)?,
        ),
        "animation" => ("insert", (*inserts.get(index?)?)?),
        "scene" => ("scene", (*scenes.get(index?)?)?),
        _ => return None,
    };
    let edge = value["edge"]
        .as_str()
        .filter(|edge| ["start", "end"].contains(edge))?;
    let offset = value["offsetSeconds"]
        .as_f64()
        .filter(|offset| offset.is_finite())?
        .clamp(-3600.0, 3600.0);
    Some(json!({"of": of, "index": index, "edge": edge,
                "offset_ms": (offset * 1000.0).round() as i64}))
}

/// A point on the timeline as the agent writes it.
pub(crate) fn anchor_for_agent(anchor: &Anchor) -> Value {
    let of = match anchor.of {
        Of::Video => "video",
        Of::Cut => "cut",
        Of::Insert => "animation",
        Of::Scene => "scene",
    };
    let edge = match anchor.edge {
        Edge::Start => "start",
        Edge::End => "end",
    };
    json!({"of": of, "index": (anchor.of != Of::Video).then_some(anchor.index),
           "edge": edge, "offsetSeconds": anchor.offset_ms as f64 / 1000.0})
}

/// Adds `soundtrack` to an agent's answer schema, offering `audio` by assetId.
pub(crate) fn with_schema(mut schema: Value, audio: &[i64], parts: Parts) -> Value {
    if audio.is_empty() {
        return schema;
    }
    let anchor = anchor_schema(parts);
    let mut until = anchor.clone();
    until["type"] = json!(["object", "null"]);
    schema["properties"]["soundtrack"] = json!({"type": "array", "items": {
        "type": "object", "additionalProperties": false,
        "required": ["assetId", "role", "from", "to", "fadeInSeconds", "fadeOutSeconds",
                     "volumeDb", "duck", "levels"],
        "properties": {
            "assetId": crate::inline_schema::checked(audio),
            "role": {"enum": ["backgroundMusic", "featuredMusic", "effect"]},
            "from": anchor,
            "to": until,
            "fadeInSeconds": {"type": ["number", "null"], "minimum": 0, "maximum": 30},
            "fadeOutSeconds": {"type": ["number", "null"], "minimum": 0, "maximum": 30},
            "volumeDb": {"type": ["number", "null"], "minimum": -40, "maximum": 10},
            "duck": {"type": ["boolean", "null"]},
            "levels": {"type": "array", "maxItems": MAX_LEVELS, "items": {
                "type": "object", "additionalProperties": false,
                "required": ["at", "db"],
                "properties": {
                    "at": anchor,
                    "db": {"type": "number", "minimum": -40, "maximum": 10},
                },
            }},
        },
    }});
    if let Some(required) = schema["required"].as_array_mut() {
        required.push(json!("soundtrack"));
    }
    schema
}

/// What the agent is told about placing sound, for `parts`.
pub(crate) fn guide(parts: Parts) -> &'static str {
    match parts {
        Parts::Footage => {
            "\n\nPlace sound anywhere with soundtrack, from the audio tracks and sound effects above. Each \
             sound starts at from and stops at to: the start or end (edge) of the whole video, of a cut \
             (index counts your cuts from 0) or of a full-screen animation (index counts your inserts from \
             0), moved by offsetSeconds, which may be negative. Leave to null for music to play to the end \
             of the video and for an effect to play to its own end. A video may use several pieces of \
             music, one after another for its sections or layered over each other. Use it for music under \
             an intro or end card alone, a different track for each chapter, a second track for one \
             stretch, a track that stops before the end, or an effect on an animation; music is lowered \
             while anyone speaks. Fades are in seconds; leave them null for \
             Arrumo's: music eases in and out. Music for the whole video can stay in music. volumeDb raises or lowers a sound by decibels (null keeps Arrumo's level). Set duck to false \
             for music that should hold its level while someone speaks (null lets it give way). levels \
             moves a sound's level over time: each point sets decibels at an anchor, ramping between \
             points and holding before the first and after the last; use it to swell music into a \
             reveal or dip it under one line. Return an empty \
             list when nothing needs placing."
        }
        Parts::Storyboard => {
            "\n\nPlace sound anywhere with soundtrack, from the audio tracks and sound effects above. Each \
             sound starts at from and stops at to: the start or end (edge) of the whole video or of a scene \
             (index counts scenes from 0), moved by offsetSeconds, which may be negative. Leave to null for \
             music to play to the end of the video and for an effect to play to its own end. A video may \
             use several pieces of music, one after another or layered. Use it for music under the first \
             or last scene alone, a different track for each part, a track that stops before the end, or an effect at \
             a moment of a scene; music is lowered under narration. Fades are in seconds; leave them null \
             for Arrumo's: music eases in and out. volumeDb raises or lowers a sound by decibels (null keeps Arrumo's level). Set duck to false \
             for music that should hold its level while someone speaks (null lets it give way). levels \
             moves a sound's level over time: each point sets decibels at an anchor, ramping between \
             points and holding before the first and after the last; use it to swell music into a \
             reveal or dip it under one line. Return an empty list when nothing needs placing."
        }
    }
}

/// Records the sounds the agent placed in `edit["soundtrack"]`, keeping offered audio and parts
/// that exist. `cuts` maps the agent's cut numbers to the edit's (dropped cuts are missing), and
/// `inserts` and `scenes` its insert and scene numbers to the edit's.
pub(crate) fn place(
    edit: &mut Value,
    answer: &Value,
    audio: &[i64],
    cuts: &[usize],
    inserts: &[Option<usize>],
    scenes: &[Option<usize>],
) {
    let anchor = |value: &Value| anchor_from_answer(value, cuts, inserts, scenes);
    let fade = |value: &Value| {
        value
            .as_f64()
            .filter(|fade| fade.is_finite())
            .map(|fade| (fade.clamp(0.0, 30.0) * 1000.0).round() as u32)
    };
    let decibels = |value: &Value| {
        value
            .as_f64()
            .filter(|db| db.is_finite())
            .map(|db| db.round().clamp(-40.0, 10.0) as i8)
    };
    let sounds: Vec<Value> = answer["soundtrack"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let asset = entry["assetId"].as_i64().filter(|id| audio.contains(id))?;
            let role = match entry["role"].as_str()? {
                "backgroundMusic" => "background_music",
                "featuredMusic" => "featured_music",
                "effect" => "effect",
                _ => return None,
            };
            let to = match &entry["to"] {
                Value::Null => Value::Null,
                to => anchor(to)?,
            };
            let mut sound = json!({
                "asset_id": asset, "role": role, "from": anchor(&entry["from"])?, "to": to,
                "fade_in_ms": fade(&entry["fadeInSeconds"]),
                "fade_out_ms": fade(&entry["fadeOutSeconds"]),
            });
            if let Some(db) = decibels(&entry["volumeDb"]).filter(|db| *db != 0) {
                sound["volume_db"] = json!(db);
            }
            if entry["duck"] == json!(false) && role != "effect" {
                sound["duck"] = json!(false);
            }
            // A point whose part was left out is dropped with it.
            let levels: Vec<Value> = entry["levels"]
                .as_array()
                .into_iter()
                .flatten()
                .take(MAX_LEVELS)
                .filter_map(|level| {
                    Some(json!({"at": anchor(&level["at"])?, "db": decibels(&level["db"])?}))
                })
                .collect();
            if !levels.is_empty() {
                sound["levels"] = json!(levels);
            }
            Some(sound)
        })
        .collect();
    if !sounds.is_empty() {
        edit["soundtrack"] = json!(sounds);
    }
}

/// An edit's placed sounds as the agent writes them, to show in a revision's earlier cuts.
pub(crate) fn for_agent(edit: &Value) -> Value {
    let anchor = anchor_for_agent;
    let seconds = |ms: Option<u32>| ms.map(|ms| f64::from(ms) / 1000.0);
    let sounds = read(edit).unwrap_or_default();
    json!(
        sounds
            .iter()
            .map(|sound| json!({
                "assetId": sound.asset_id,
                "role": match sound.role {
                    Role::BackgroundMusic => "backgroundMusic",
                    Role::FeaturedMusic => "featuredMusic",
                    Role::Effect => "effect",
                },
                "from": anchor(&sound.from),
                "to": sound.to.as_ref().map(anchor),
                "fadeInSeconds": seconds(sound.fade_in_ms),
                "fadeOutSeconds": seconds(sound.fade_out_ms),
                "volumeDb": sound.volume_db,
                "duck": sound.duck,
                "levels": sound.levels.iter()
                    .map(|level| json!({"at": anchor(&level.at), "db": level.db}))
                    .collect::<Vec<_>>(),
            }))
            .collect::<Vec<_>>()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(kind: PartKind, start: f64, end: f64) -> RenderedPart {
        RenderedPart { kind, start, end }
    }

    /// An intro card, two cuts and an end card.
    fn parts() -> Vec<RenderedPart> {
        vec![
            part(PartKind::Insert { before_cut: 0 }, 0.0, 2.0),
            part(PartKind::Cut(0), 2.0, 12.0),
            part(PartKind::Cut(1), 12.0, 20.0),
            part(PartKind::Insert { before_cut: 2 }, 20.0, 25.0),
        ]
    }

    fn anchor(of: Of, index: usize, edge: Edge, offset_ms: i64) -> Anchor {
        Anchor {
            of,
            index,
            edge,
            offset_ms,
        }
    }

    #[test]
    fn anchors_land_on_their_parts() {
        let parts = parts();
        let cuts = [(7, 0, 10_000), (7, 30_000, 38_000)];
        let layout = Layout {
            parts: &parts,
            inserts: &[0, 2],
            cuts: &cuts,
            clips: &cuts,
        };
        let at = |anchor: Anchor| layout.seconds(&anchor);
        assert_eq!(at(anchor(Of::Insert, 1, Edge::Start, 0)), Some(20.0));
        assert_eq!(at(anchor(Of::Cut, 1, Edge::End, -1500)), Some(10.5 + 8.0));
        assert_eq!(at(anchor(Of::Video, 0, Edge::End, -3000)), Some(22.0));
        assert_eq!(
            at(anchor(Of::Video, 0, Edge::Start, -3000)),
            Some(0.0),
            "kept in the video"
        );
        assert_eq!(
            at(anchor(Of::Cut, 5, Edge::Start, 0)),
            None,
            "a cut this format lacks"
        );
        assert_eq!(at(anchor(Of::Insert, 2, Edge::Start, 0)), None);
    }

    #[test]
    fn a_retimed_cut_ends_where_its_part_ends() {
        let parts = parts();
        // Cut 0 plays 4 seconds of footage slowed to fill its 10-second part, and cut 1 plays
        // 12 seconds sped up into 8.
        let cuts = [(7, 0, 4_000), (7, 30_000, 42_000)];
        let layout = Layout {
            parts: &parts,
            inserts: &[0, 2],
            cuts: &cuts,
            clips: &cuts,
        };
        let at = |anchor: Anchor| layout.seconds(&anchor);
        assert_eq!(at(anchor(Of::Cut, 0, Edge::End, 0)), Some(12.0));
        assert_eq!(at(anchor(Of::Cut, 0, Edge::Start, 500)), Some(2.5));
        assert_eq!(at(anchor(Of::Cut, 1, Edge::End, -1000)), Some(19.0));
        // A portrait cut of other footage, which holds the cut's start, is still found by time.
        let portrait = [(7, 0, 4_000), (7, 28_000, 31_000)];
        let layout = Layout {
            clips: &portrait,
            ..layout
        };
        assert_eq!(
            layout.seconds(&anchor(Of::Cut, 1, Edge::Start, 0)),
            Some(14.0)
        );
    }

    #[test]
    fn a_cut_is_found_where_a_format_plays_its_footage() {
        // The edit's cuts: two pieces of footage 7 and one of footage 8.
        let cuts = [(7, 0, 10_000), (7, 30_000, 38_000), (8, 5_000, 9_000)];
        // A portrait format plays footage 7 from 28 s to 40 s, then all of footage 8.
        let clips = [(7, 28_000, 40_000), (8, 0, u32::MAX)];
        let parts = [
            part(PartKind::Cut(0), 0.0, 12.0),
            part(PartKind::Insert { before_cut: 1 }, 12.0, 14.0),
            part(PartKind::Cut(1), 14.0, 30.0),
        ];
        let layout = Layout {
            parts: &parts,
            inserts: &[1],
            cuts: &cuts,
            clips: &clips,
        };
        let at = |index: usize, edge: Edge| layout.seconds(&anchor(Of::Cut, index, edge, 0));
        assert_eq!(
            at(0, Edge::Start),
            None,
            "its footage is not in this format"
        );
        assert_eq!(
            (at(1, Edge::Start), at(1, Edge::End)),
            (Some(2.0), Some(10.0))
        );
        assert_eq!(
            (at(2, Edge::Start), at(2, Edge::End)),
            (Some(19.0), Some(23.0))
        );
        let shorter = [(7, 28_000, 34_000)];
        let parts = [part(PartKind::Cut(0), 0.0, 6.0)];
        let layout = Layout {
            parts: &parts,
            clips: &shorter,
            ..layout
        };
        assert_eq!(
            layout.seconds(&anchor(Of::Cut, 1, Edge::End, 0)),
            Some(6.0),
            "an end past the format's cut stops with it"
        );
    }

    #[test]
    fn music_under_the_end_card_alone_eases_in_and_out() {
        let parts = parts();
        let layout = Layout {
            parts: &parts,
            inserts: &[0, 2],
            cuts: &[],
            clips: &[],
        };
        let sound = PlacedSound {
            asset_id: 4,
            role: Role::BackgroundMusic,
            from: anchor(Of::Insert, 1, Edge::Start, 0),
            to: None,
            fade_in_ms: None,
            fade_out_ms: None,
            volume_db: None,
            duck: None,
            levels: Vec::new(),
        };
        let effect = PlacedSound {
            asset_id: 5,
            role: Role::Effect,
            from: anchor(Of::Insert, 0, Edge::End, -200),
            ..sound.clone()
        };
        let laid = lay(
            &[(sound, "music.wav".into()), (effect, "whoosh.wav".into())],
            &layout,
        );
        assert_eq!(laid.len(), 2);
        assert_eq!((laid[0].start, laid[0].end), (20.0, Some(25.0)));
        assert_eq!((laid[0].fade_in, laid[0].fade_out), (0.5, 1.5));
        assert_eq!((laid[1].start, laid[1].end), (1.8, None));
        let graph = mix_graph(&laid);
        assert!(graph.contains(
            "[1:a:0]aformat=sample_rates=48000:channel_layouts=stereo,atrim=duration=5.000"
        ));
        assert!(graph.contains("adelay=delays=20000:all=1[s0]"), "{graph}");
        assert!(graph.contains("[s0]amix=inputs=1:normalize=0:duration=longest,apad[bed]"));
        assert!(graph.ends_with("[speech][ducked][s1]amix=inputs=3:normalize=0:duration=first,alimiter=limit=0.84:level=false,aresample=48000[audio]"), "{graph}");
    }

    #[test]
    fn the_agent_places_sound_on_the_parts_it_kept() {
        let answer = json!({"inserts": [
                {"animation": 0, "beforeCut": 0}, {"animation": 9, "beforeCut": 1},
                {"animation": 1, "beforeCut": 3}],
            "soundtrack": [
                {"assetId": 7, "role": "backgroundMusic", "to": null, "fadeInSeconds": null, "fadeOutSeconds": 2.5,
                 "from": {"of": "animation", "index": 2, "edge": "start", "offsetSeconds": 0}},
                {"assetId": 8, "role": "effect", "to": null, "fadeInSeconds": null, "fadeOutSeconds": null,
                 "from": {"of": "cut", "index": 2, "edge": "end", "offsetSeconds": -0.5}},
                {"assetId": 8, "role": "effect", "to": null, "fadeInSeconds": null, "fadeOutSeconds": null,
                 "from": {"of": "cut", "index": 1, "edge": "start", "offsetSeconds": 0}},
                {"assetId": 99, "role": "effect", "to": null, "fadeInSeconds": null, "fadeOutSeconds": null,
                 "from": {"of": "video", "index": null, "edge": "start", "offsetSeconds": 0}},
                {"assetId": 8, "role": "effect", "to": null, "fadeInSeconds": null, "fadeOutSeconds": null,
                 "from": {"of": "animation", "index": 1, "edge": "start", "offsetSeconds": 0}}]});
        // Gain, ducking and level points are kept, rounded and clamped; a point on a missing
        // part is dropped.
        let mut shaped = json!({});
        let at = |index: u32| json!({"of": "video", "index": null, "edge": "start", "offsetSeconds": index});
        let levelled = json!({"soundtrack": [
            {"assetId": 7, "role": "backgroundMusic", "to": null, "fadeInSeconds": null,
             "fadeOutSeconds": null, "volumeDb": 99.4, "duck": false,
             "from": at(0),
             "levels": [{"at": at(2), "db": -12.4},
                        {"at": {"of": "cut", "index": 9, "edge": "start", "offsetSeconds": 0}, "db": 0}]}]});
        place(&mut shaped, &levelled, &[7], &[0], &[], &[]);
        let sound = &read(&shaped).unwrap()[0];
        assert_eq!((sound.volume_db, sound.duck), (Some(10), Some(false)));
        assert_eq!(sound.levels.len(), 1);
        assert_eq!(sound.levels[0].db, -12);
        assert_eq!(for_agent(&shaped)[0]["levels"][0]["db"], json!(-12));
        // A storyboard's scenes are renumbered when one cannot be drawn.
        let mut board = json!({});
        let scored = json!({"soundtrack": [
            {"assetId": 7, "role": "featuredMusic", "to": null, "fadeInSeconds": null, "fadeOutSeconds": null,
             "from": {"of": "scene", "index": 2, "edge": "start", "offsetSeconds": 0}},
            {"assetId": 7, "role": "featuredMusic", "to": null, "fadeInSeconds": null, "fadeOutSeconds": null,
             "from": {"of": "scene", "index": 1, "edge": "start", "offsetSeconds": 0}}]});
        place(
            &mut board,
            &scored,
            &[7],
            &[],
            &[],
            &[Some(0), None, Some(1)],
        );
        assert_eq!(board["soundtrack"].as_array().unwrap().len(), 1);
        assert_eq!(board["soundtrack"][0]["from"]["index"], json!(1));
        // As place_motion numbers them: the second insert names a missing animation.
        let inserts = [Some(0), None, Some(1)];
        let mut edit = json!({});
        // The agent's cut 1 was dropped, so its cut 2 is the edit's cut 1.
        place(&mut edit, &answer, &[7, 8], &[0, 2], &inserts, &[]);
        assert_eq!(
            edit["soundtrack"],
            json!([
                {"asset_id": 7, "role": "background_music", "to": null, "fade_in_ms": null, "fade_out_ms": 2500,
                 "from": {"of": "insert", "index": 1, "edge": "start", "offset_ms": 0}},
                {"asset_id": 8, "role": "effect", "to": null, "fade_in_ms": null, "fade_out_ms": null,
                 "from": {"of": "cut", "index": 1, "edge": "end", "offset_ms": -500}},
            ])
        );
        let shown = for_agent(&edit);
        assert_eq!(
            shown[0]["from"],
            json!({"of": "animation", "index": 1, "edge": "start", "offsetSeconds": 0.0})
        );
        assert_eq!(shown[0]["fadeOutSeconds"], json!(2.5));
        assert_eq!(shown[1]["role"], json!("effect"));
        let sounds = read(&edit).unwrap();
        assert_eq!(sounds[0].from, anchor(Of::Insert, 1, Edge::Start, 0));
        assert_eq!(sounds[1].role, Role::Effect);
        assert!(read(&json!({"soundtrack": [{"asset_id": 1}]})).is_err());
    }
}
