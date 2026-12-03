//! Where a footage video's parts are heard: J and L cuts, and each cut's own level. A sound shift
//! moves a join in the sound only, so the part before keeps playing over the start of the next
//! (an L cut) or the next is heard before it is seen (a J cut). Pictures, part starts and the
//! video's length stay as they are.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, io};

use crate::TranscriptWord;
use crate::clip_render::PartKind;
use crate::part_transitions::Into;
use crate::soundtrack::Footage;

/// The longest shift an edit may ask for, in milliseconds.
const MAX_MS: i32 = 3000;
/// A shift shorter than this is not heard as one and is left out.
const SHORTEST: f64 = 0.1;
/// The quietest and loudest a cut's own sound may be set, in decibels.
const DB_RANGE: std::ops::RangeInclusive<i64> = -40..=10;

/// A join whose sound moves: positive `ms` carries the part before over the start of `into`,
/// negative starts `into`'s sound that long before its picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct SoundShift {
    pub into: Into,
    pub ms: i32,
}

/// A cut's own sound: decibels added, or silent.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct CutLevel {
    pub volume_db: f64,
    pub muted: bool,
}

/// The sound shifts an edit asks for.
pub(crate) fn read_shifts(edit: &Value) -> io::Result<Vec<SoundShift>> {
    let Some(list) = edit.get("sound_shifts") else {
        return Ok(Vec::new());
    };
    let shifts: Vec<SoundShift> = serde_json::from_value(list.clone()).map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("The edit's sound shifts are not valid: {error}"),
        )
    })?;
    if shifts.iter().any(|shift| shift.ms.abs() > MAX_MS) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "A sound shift in the edit is too long",
        ));
    }
    Ok(shifts)
}

/// Each of the edit's cuts' own level, in the edit's order.
pub(crate) fn read_levels(edit: &Value) -> Vec<CutLevel> {
    edit["cuts"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|cut| CutLevel {
            volume_db: cut["volume_db"]
                .as_i64()
                .filter(|db| DB_RANGE.contains(db))
                .map_or(0.0, |db| db as f64),
            muted: cut["muted"] == json!(true),
        })
        .collect()
}

/// The level of each cut a format plays: the level of the edit's cut that holds its start, so a
/// format that cuts its own way keeps a muted moment muted.
pub(crate) fn levels_for(
    cuts: &[Footage],
    levels: &[CutLevel],
    clips: &[Footage],
) -> Vec<CutLevel> {
    clips
        .iter()
        .enumerate()
        .map(|(index, clip)| {
            let same = cuts.get(index) == Some(clip);
            let holder = if same {
                Some(index)
            } else {
                let &(asset, start, _) = clip;
                cuts.iter()
                    .position(|&(other, from, to)| other == asset && (from..to).contains(&start))
            };
            holder
                .and_then(|holder| levels.get(holder).copied())
                .unwrap_or_default()
        })
        .collect()
}

/// Seconds the sound's join moves at each join of a format whose parts are `parts`, positive when
/// the part before carries over. A shift is left out when the part that would play longer is not
/// a cut this format plays as the edit does, when the two cuts follow on in one footage, or when
/// it would take more than half of either part.
pub(crate) fn plan(
    shifts: &[SoundShift],
    parts: &[(PartKind, f64)],
    inserts: &[usize],
    cuts: &[Footage],
    clips: &[Footage],
) -> Vec<f64> {
    let mut seconds = vec![0.0; parts.len().saturating_sub(1)];
    let plays_as_edited =
        |index: usize| cuts.get(index).is_some() && cuts.get(index) == clips.get(index);
    for shift in shifts {
        let Some(at) = crate::part_transitions::part_at(shift.into, parts, inserts, cuts, clips)
            .filter(|&at| at > 0)
        else {
            continue;
        };
        let wanted = f64::from(shift.ms) / 1000.0;
        let longer = if wanted > 0.0 {
            parts[at - 1].0
        } else {
            parts[at].0
        };
        let PartKind::Cut(longer) = longer else {
            continue;
        };
        if !plays_as_edited(longer) {
            continue;
        }
        if let (PartKind::Cut(before), PartKind::Cut(after)) = (parts[at - 1].0, parts[at].0)
            && let (Some(&(one, _, end)), Some(&(other, start, _))) =
                (clips.get(before), clips.get(after))
            && one == other
            && start.abs_diff(end) < 40
        {
            continue;
        }
        if wanted.abs() < SHORTEST
            || wanted.abs() > parts[at - 1].1 / 2.0
            || wanted.abs() > parts[at].1 / 2.0
        {
            continue;
        }
        seconds[at - 1] = wanted;
    }
    seconds
}

/// One part's sound: heard from `head` seconds after the part starts until `tail` seconds after
/// it ends (negative is before), with `gain_db` added, or silent.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Heard {
    pub head: f64,
    pub tail: f64,
    pub gain_db: f64,
    pub muted: bool,
}

impl Heard {
    /// Whether the part sounds exactly as it was rendered.
    pub(crate) fn is_plain(&self) -> bool {
        self.head == 0.0 && self.tail == 0.0 && self.gain_db == 0.0 && !self.muted
    }
}

/// What each part is heard as, from the shifts at its joins and the levels of the cuts it plays.
pub(crate) fn heard(parts: &[PartKind], shifts: &[f64], levels: &[CutLevel]) -> Vec<Heard> {
    parts
        .iter()
        .enumerate()
        .map(|(at, kind)| {
            let level = match kind {
                PartKind::Cut(index) => levels.get(*index).copied().unwrap_or_default(),
                _ => CutLevel::default(),
            };
            Heard {
                head: at
                    .checked_sub(1)
                    .and_then(|before| shifts.get(before))
                    .copied()
                    .unwrap_or(0.0),
                tail: shifts.get(at).copied().unwrap_or(0.0),
                gain_db: level.volume_db,
                muted: level.muted,
            }
        })
        .collect()
}

/// Adds `soundShifts`, and a level and mute to each cut, to an agent's footage answer schema.
pub(crate) fn with_schema(mut schema: Value) -> Value {
    schema["properties"]["soundShifts"] = json!({"type": "array", "items": {
        "type": "object", "additionalProperties": false,
        "required": ["into", "seconds"],
        "properties": {
            "into": {
                "type": "object", "additionalProperties": false,
                "required": ["of", "index"],
                "properties": {
                    "of": {"enum": ["cut", "animation"]},
                    "index": {"type": "integer", "minimum": 0},
                },
            },
            "seconds": {"type": "number", "minimum": -3, "maximum": 3},
        },
    }});
    if let Some(required) = schema["required"].as_array_mut() {
        required.push(json!("soundShifts"));
    }
    let cut = &mut schema["properties"]["cuts"]["items"];
    if cut.is_object() {
        cut["properties"]["volumeDb"] =
            json!({"type": ["number", "null"], "minimum": -40, "maximum": 10});
        cut["properties"]["mute"] = json!({"type": ["boolean", "null"]});
        if let Some(required) = cut["required"].as_array_mut() {
            required.extend([json!("volumeDb"), json!("mute")]);
        }
    }
    schema
}

/// What the agent is told about J and L cuts and cut levels.
pub(crate) const GUIDE: &str = "\n\nA cut's sound starts and stops with its picture unless you \
    shift the join in soundShifts, named by the part it leads into as for transitions. Positive \
    seconds keep the cut before playing over the start of that part (an L cut: a sentence ends \
    over the next shot or a card); negative seconds bring in the next cut's sound before its \
    picture (a J cut: we hear the next scene coming). Only the sound moves, by at most half of \
    either part, and Arrumo shortens a shift so no word is cut in half or lost; one that cannot \
    fit is left out. Shift only where speech or sound runs across the join with purpose, and \
    return an empty list otherwise. On a cut, volumeDb raises or lowers its own sound and mute \
    silences it, for footage whose sound adds nothing under music; leave both null to keep it.";

/// The parts around a join in the edit's own order: whether the part before is a cut (and which),
/// and the part the join leads into.
fn neighbours(into: Into, inserts: &[usize]) -> Option<(Option<usize>, Option<usize>)> {
    let previous_cut = |before_cut: usize| {
        if inserts.contains(&before_cut) {
            Some(None)
        } else {
            before_cut.checked_sub(1).map(Some)
        }
    };
    match into {
        Into::Cut(index) => Some((previous_cut(index)?, Some(index))),
        Into::Insert(number) => {
            let before = *inserts.get(number)?;
            let earlier = inserts[..number].contains(&before);
            let previous = if earlier {
                None
            } else {
                Some(before.checked_sub(1)?)
            };
            Some((previous, None))
        }
    }
}

/// A cut's footage, as seconds in its source, with the source's words and length.
struct Side<'a> {
    start: f64,
    end: f64,
    words: &'a [TranscriptWord],
    duration: f64,
}

/// The longest shift up to `wanted` that loses no word and cuts none in half: the part that
/// plays longer must reach no further than its source and end or start between words, and the
/// part heard for less must lose no words. `None` when what is left is too short to hear.
fn clean_shift(wanted: f64, before: Option<&Side>, after: Option<&Side>) -> Option<f64> {
    let mut length = wanted.abs();
    let splits = |words: &[TranscriptWord], at: f64| {
        words
            .iter()
            .find(|word| word.start < at && at < word.end)
            .map(|word| (word.start, word.end))
    };
    if wanted > 0.0 {
        let longer = before?;
        length = length.min(longer.duration - longer.end);
        if let Some(shorter) = after {
            for word in shorter.words.iter().filter(|word| word.end > shorter.start) {
                length = length.min((word.start - shorter.start).max(0.0));
            }
        }
        while let Some((start, _)) = splits(longer.words, longer.end + length) {
            length = start - longer.end;
        }
    } else {
        let longer = after?;
        length = length.min(longer.start);
        if let Some(shorter) = before {
            for word in shorter.words.iter().filter(|word| word.start < shorter.end) {
                length = length.min((shorter.end - word.end).max(0.0));
            }
        }
        while let Some((_, end)) = splits(longer.words, longer.start - length) {
            length = longer.start - end;
        }
    }
    (length >= SHORTEST).then(|| length.copysign(wanted))
}

/// Records the agent's sound shifts in `edit`, on parts the edit kept and shortened to fall
/// between words. `cuts` maps the agent's cut numbers to the edit's and `inserts` its insert
/// numbers; `words` and `durations` hold each source's transcript words and length.
pub(crate) fn place(
    edit: &mut Value,
    answer: &Value,
    (cuts, inserts): (&[usize], &[Option<usize>]),
    words: &BTreeMap<i64, Vec<TranscriptWord>>,
    durations: &BTreeMap<i64, f64>,
) {
    let befores: Vec<usize> = edit["motion_inserts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|insert| insert["before_cut"].as_u64().map(|cut| cut as usize))
        .collect();
    let edited = edit["cuts"].as_array().cloned().unwrap_or_default();
    let no_words = Vec::new();
    let side = |index: usize| {
        let cut = edited.get(index)?;
        let asset = cut["asset_id"].as_i64()?;
        Some(Side {
            start: cut["start_ms"].as_f64()? / 1000.0,
            end: cut["end_ms"].as_f64()? / 1000.0,
            words: words.get(&asset).unwrap_or(&no_words),
            duration: *durations.get(&asset)?,
        })
    };
    let shifts: Vec<Value> = answer["soundShifts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let index = entry["into"]["index"].as_u64()? as usize;
            let (into, json_into) = match entry["into"]["of"].as_str()? {
                "cut" => {
                    let kept = cuts.iter().position(|&origin| origin == index)?;
                    (Into::Cut(kept), json!({"of": "cut", "index": kept}))
                }
                "animation" => {
                    let kept = (*inserts.get(index)?)?;
                    (Into::Insert(kept), json!({"of": "insert", "index": kept}))
                }
                _ => return None,
            };
            let wanted = entry["seconds"]
                .as_f64()
                .filter(|seconds| seconds.is_finite())?
                .clamp(-3.0, 3.0);
            let (before, after) = neighbours(into, &befores)?;
            let before = before.and_then(side);
            let after = after.and_then(side);
            let length = clean_shift(wanted, before.as_ref(), after.as_ref())?;
            Some(json!({"into": json_into, "ms": (length * 1000.0).round() as i32}))
        })
        .collect();
    if !shifts.is_empty() {
        edit["sound_shifts"] = json!(shifts);
    }
}

/// An edit's sound shifts as the agent writes them, for a revision's earlier cuts.
pub(crate) fn for_agent(edit: &Value) -> Value {
    json!(
        read_shifts(edit)
            .unwrap_or_default()
            .iter()
            .map(|shift| {
                let (of, index) = match shift.into {
                    Into::Cut(index) => ("cut", index),
                    Into::Insert(index) => ("animation", index),
                };
                json!({"into": {"of": of, "index": index}, "seconds": f64::from(shift.ms) / 1000.0})
            })
            .collect::<Vec<_>>()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(start: f64, end: f64) -> TranscriptWord {
        TranscriptWord {
            text: "word".into(),
            start,
            end,
            speaker_id: None,
        }
    }

    #[test]
    fn shifts_land_on_their_joins_and_keep_within_their_parts() {
        // An intro card, three cuts (the second follows on from the first) and an end card.
        let parts = [
            (PartKind::Insert { before_cut: 0 }, 2.0),
            (PartKind::Cut(0), 4.0),
            (PartKind::Cut(1), 3.0),
            (PartKind::Cut(2), 5.0),
            (PartKind::Insert { before_cut: 3 }, 2.0),
        ];
        let cuts = [(1, 0, 4000), (1, 4000, 7000), (2, 0, 5000)];
        let shift = |into, ms| SoundShift { into, ms };
        let planned = plan(
            &[
                shift(Into::Cut(0), 500),    // the card carries over the cut: no
                shift(Into::Cut(0), -500),   // the cut starts under the card: J
                shift(Into::Cut(1), 300),    // follows on in one footage: no
                shift(Into::Cut(2), 400),    // L
                shift(Into::Insert(1), 900), // the last cut over the end card: L
            ],
            &parts,
            &[0, 3],
            &cuts,
            &cuts,
        );
        assert_eq!(planned, [-0.5, 0.0, 0.4, 0.9]);
        // More than half of the end card, or a cut played differently, is left out.
        let long = plan(
            &[shift(Into::Insert(1), 1100)],
            &parts,
            &[0, 3],
            &cuts,
            &cuts,
        );
        assert_eq!(long, [0.0; 4]);
        let mut portrait = cuts;
        portrait[2] = (2, 1000, 5000);
        let moved = plan(
            &[shift(Into::Cut(2), 400)],
            &parts,
            &[0, 3],
            &cuts,
            &portrait,
        );
        assert_eq!(moved, [0.0; 4]);

        let kinds: Vec<PartKind> = parts.iter().map(|(kind, _)| *kind).collect();
        let levels = [
            CutLevel::default(),
            CutLevel {
                volume_db: -6.0,
                muted: false,
            },
            CutLevel {
                volume_db: 0.0,
                muted: true,
            },
        ];
        let heard = heard(&kinds, &planned, &levels);
        assert_eq!((heard[0].head, heard[0].tail), (0.0, -0.5));
        assert_eq!((heard[1].head, heard[1].tail), (-0.5, 0.0));
        assert_eq!(heard[2].gain_db, -6.0);
        assert_eq!(
            (heard[3].head, heard[3].tail, heard[3].muted),
            (0.4, 0.9, true)
        );
        assert_eq!(heard[4].head, 0.9);
        assert!(!heard[1].is_plain() && Heard::default().is_plain());
    }

    #[test]
    fn a_format_that_cuts_its_own_way_keeps_muted_moments_muted() {
        let cuts = [(1, 0, 4000), (1, 9000, 12000)];
        let levels = [
            CutLevel::default(),
            CutLevel {
                volume_db: 0.0,
                muted: true,
            },
        ];
        let own = levels_for(
            &cuts,
            &levels,
            &[(1, 10000, 11000), (1, 500, 2000), (3, 0, 1)],
        );
        assert_eq!(
            own.iter().map(|level| level.muted).collect::<Vec<_>>(),
            [true, false, false]
        );
    }

    #[test]
    fn shifts_stop_short_of_words() {
        let speech = [word(0.2, 0.6), word(4.1, 4.5), word(4.6, 5.0)];
        let before = Side {
            start: 1.0,
            end: 4.0,
            words: &speech,
            duration: 10.0,
        };
        let quiet = Side {
            start: 2.0,
            end: 6.0,
            words: &[],
            duration: 6.5,
        };
        let tenths = |shift: Option<f64>| shift.map(|shift| (shift * 10.0).round());
        // An L cut that would end inside the word at 4.6–5.0 stops before it.
        assert_eq!(
            tenths(clean_shift(0.8, Some(&before), Some(&quiet))),
            Some(6.0)
        );
        // The next cut speaks 0.3 s in, so carrying over loses no more than that.
        let talking = Side {
            words: &[word(2.3, 2.8)],
            ..quiet
        };
        let silent = Side {
            words: &[],
            ..before
        };
        assert_eq!(
            tenths(clean_shift(0.8, Some(&silent), Some(&talking))),
            Some(3.0)
        );
        // Ending inside a word, with no room before it, leaves the shift out.
        assert_eq!(clean_shift(0.3, Some(&before), Some(&talking)), None);
        // A J cut may not reach before its source, nor drop the words the cut before ends on.
        let early = Side {
            start: 0.15,
            ..quiet
        };
        assert_eq!(clean_shift(-0.5, Some(&quiet), Some(&early)), Some(-0.15));
        let ends_talking = Side {
            words: &[word(5.7, 5.95)],
            ..quiet
        };
        assert_eq!(clean_shift(-0.5, Some(&ends_talking), Some(&quiet)), None);
        // An L cut needs a cut before to carry over, and a J cut a cut after.
        assert_eq!(clean_shift(0.5, None, Some(&quiet)), None);
        assert_eq!(clean_shift(-0.5, Some(&quiet), None), None);
        assert_eq!(clean_shift(0.5, Some(&quiet), None), Some(0.5));
    }

    #[test]
    fn the_agent_shifts_joins_between_the_parts_it_kept() {
        let mut edit = json!({
            "cuts": [{"asset_id": 1, "start_ms": 1000, "end_ms": 4000},
                     {"asset_id": 2, "start_ms": 2000, "end_ms": 6000}],
            "motion_inserts": [{"before_cut": 2, "animation": 0}],
        });
        let answer = json!({"soundShifts": [
            {"into": {"of": "cut", "index": 2}, "seconds": 0.5},
            {"into": {"of": "cut", "index": 1}, "seconds": 0.5},
            {"into": {"of": "animation", "index": 0}, "seconds": -0.5},
            {"into": {"of": "animation", "index": 0}, "seconds": 2.5},
        ]});
        let durations = BTreeMap::from([(1, 10.0), (2, 10.0)]);
        place(
            &mut edit,
            &answer,
            (&[0, 2], &[Some(0)]),
            &BTreeMap::new(),
            &durations,
        );
        // Agent cut 1 was dropped; a J cut into a card has nothing to start early.
        assert_eq!(
            edit["sound_shifts"],
            json!([{"into": {"of": "cut", "index": 1}, "ms": 500},
                   {"into": {"of": "insert", "index": 0}, "ms": 2500}])
        );
        assert_eq!(for_agent(&edit)[0]["seconds"], json!(0.5));
        assert_eq!(read_shifts(&edit).unwrap().len(), 2);
        let levels =
            read_levels(&json!({"cuts": [{"volume_db": -6}, {"muted": true}, {"volume_db": 90}]}));
        assert_eq!(
            levels
                .iter()
                .map(|level| (level.volume_db, level.muted))
                .collect::<Vec<_>>(),
            [(-6.0, false), (0.0, true), (0.0, false)]
        );
        assert_eq!(levels[2], CutLevel::default());
    }
}
