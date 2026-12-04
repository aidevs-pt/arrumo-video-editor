//! Transitions between the parts of a footage video (its cuts and full-screen animations), and
//! fades from and to black at its start and end. A transition is named by the part it leads into
//! and centred on the join, so every part keeps its start and end and the video its length.
//!
//! A transition may also draw one of the edit's animations over the join, on top of both parts
//! and of any built-in transition: only its layers are drawn, never its background, so the
//! parts show wherever it draws nothing.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{io, ops::Range};

use crate::clip_render::PartKind;
use crate::scene_transitions::Transition;
use crate::soundtrack::Footage;

/// Frames per second footage videos are rendered at.
const FPS: f64 = 30.0;
/// The longest transition or fade an edit may ask for, in milliseconds.
const MAX_MS: u32 = 3000;
/// How far from its join an animation drawn over it may start, in milliseconds.
const MAX_OFFSET_MS: i32 = 10_000;

/// The part a transition leads into.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "of", content = "index", rename_all = "snake_case")]
pub(crate) enum Into {
    Cut(usize),
    Insert(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize)]
pub(crate) struct PartTransition {
    pub into: Into,
    pub kind: Transition,
    /// How long it lasts; `None` uses the kind's own length.
    pub ms: Option<u32>,
    /// The edit's animation drawn over the join.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub animation: Option<usize>,
    /// When that animation starts, from the join (before it when negative); `None` centres it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_ms: Option<i32>,
}

/// An edit's transitions and its fades from and to black.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Joins {
    pub transitions: Vec<PartTransition>,
    pub fade_in_ms: u32,
    pub fade_out_ms: u32,
}

impl Joins {
    pub(crate) fn is_empty(&self) -> bool {
        self.transitions.is_empty() && self.fade_in_ms == 0 && self.fade_out_ms == 0
    }
}

/// The transitions and fades an edit asks for.
pub(crate) fn read(edit: &Value) -> io::Result<Joins> {
    let invalid = |problem: String| io::Error::new(io::ErrorKind::InvalidData, problem);
    let transitions: Vec<PartTransition> = match edit.get("transitions") {
        Some(list) => serde_json::from_value(list.clone())
            .map_err(|error| invalid(format!("The edit's transitions are not valid: {error}")))?,
        None => Vec::new(),
    };
    let fade = |key: &str| -> io::Result<u32> {
        match edit.get(key) {
            None | Some(Value::Null) => Ok(0),
            Some(value) => value
                .as_u64()
                .and_then(|ms| u32::try_from(ms).ok())
                .filter(|&ms| ms <= MAX_MS)
                .ok_or_else(|| invalid(format!("The edit's {key} is not valid"))),
        }
    };
    if transitions
        .iter()
        .any(|transition| transition.ms.is_some_and(|ms| ms > MAX_MS))
    {
        return Err(invalid("A transition in the edit is too long".into()));
    }
    if transitions.iter().any(|transition| {
        transition
            .start_ms
            .is_some_and(|ms| ms.abs() > MAX_OFFSET_MS)
    }) {
        return Err(invalid(
            "A transition's animation starts too far from its join".into(),
        ));
    }
    Ok(Joins {
        transitions,
        fade_in_ms: fade("fade_in_ms")?,
        fade_out_ms: fade("fade_out_ms")?,
    })
}

/// The transitions of one format's video: `seconds[j]` and `kinds[j]` join part `j` to the next,
/// and zero seconds is a plain cut.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Plan {
    pub seconds: Vec<f64>,
    pub kinds: Vec<Transition>,
    pub fade_in: f64,
    pub fade_out: f64,
}

/// Whole even frames, so each side of a join gives a whole number of frames.
fn even_frames(seconds: f64) -> f64 {
    ((seconds * FPS / 2.0 + 1e-6).floor() * 2.0).max(0.0) / FPS
}

/// Places `joins` on a format whose parts are `parts` (kind and length, in playing order).
/// `inserts` holds each inserted animation's `before_cut` in the edit's order, `cuts` the edit's
/// cuts and `clips` the cuts this format plays. A transition into a cut the format plays
/// differently, or into the first part, is left out, as is one between two cuts that follow on
/// in the same footage.
pub(crate) fn plan(
    joins: &Joins,
    parts: &[(PartKind, f64)],
    inserts: &[usize],
    cuts: &[Footage],
    clips: &[Footage],
) -> Plan {
    let mut seconds = vec![0.0; parts.len().saturating_sub(1)];
    let mut kinds = vec![Transition::None; seconds.len()];
    for transition in &joins.transitions {
        let Some(at) = part_at(transition.into, parts, inserts, cuts, clips).filter(|&at| at > 0)
        else {
            continue;
        };
        let wanted = transition
            .ms
            .map_or(transition.kind.seconds(), |ms| f64::from(ms) / 1000.0);
        // Cuts that follow on in the same footage, or come back to it within the transition,
        // would show the same moments on both sides of it.
        if let (PartKind::Cut(before), PartKind::Cut(after)) = (parts[at - 1].0, parts[at].0)
            && let (Some(&(one, from, end)), Some(&(other, start, to))) =
                (clips.get(before), clips.get(after))
            && one == other
            && f64::from(start.max(from)) < f64::from(end.min(to)) + wanted * 1000.0
        {
            continue;
        }
        let longest = wanted.min(parts[at - 1].1 / 2.0).min(parts[at].1 / 2.0);
        let length = if transition.kind.is_none() {
            0.0
        } else {
            even_frames(longest)
        };
        seconds[at - 1] = if length >= 2.0 / FPS { length } else { 0.0 };
        kinds[at - 1] = if seconds[at - 1] > 0.0 {
            transition.kind
        } else {
            Transition::None
        };
    }
    let edge = |ms: u32, part: Option<&(PartKind, f64)>| {
        part.map_or(0.0, |(_, length)| (f64::from(ms) / 1000.0).min(*length))
    };
    Plan {
        seconds,
        kinds,
        fade_in: edge(joins.fade_in_ms, parts.first()),
        fade_out: edge(joins.fade_out_ms, parts.last()),
    }
}

/// Where in `parts` the part `into` names plays, unless it is a cut this format plays differently.
pub(crate) fn part_at(
    into: Into,
    parts: &[(PartKind, f64)],
    inserts: &[usize],
    cuts: &[Footage],
    clips: &[Footage],
) -> Option<usize> {
    match into {
        Into::Cut(index) if cuts.get(index).is_some() && cuts.get(index) == clips.get(index) => {
            parts
                .iter()
                .position(|(kind, _)| *kind == PartKind::Cut(index))
        }
        Into::Cut(_) => None,
        Into::Insert(number) => inserts.get(number).and_then(|&before| {
            let nth = inserts[..number]
                .iter()
                .filter(|&&other| other == before)
                .count();
            parts
                .iter()
                .enumerate()
                .filter(|(_, (kind, _))| *kind == PartKind::Insert { before_cut: before })
                .nth(nth)
                .map(|(at, _)| at)
        }),
    }
}

/// An animation drawn over a join: the edit's animation number and when it starts, in seconds of
/// the video, for an animation `seconds` long.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct DrawnJoin {
    pub animation: usize,
    pub start: f64,
}

/// The animations `joins` draw over the joins of a format whose parts are `parts`, with `length`
/// giving each animation's length. Joins are found as in [`plan`], except that cuts following on
/// in the same footage may still be drawn over. An animation is kept inside the video.
pub(crate) fn drawn(
    joins: &Joins,
    parts: &[(PartKind, f64)],
    inserts: &[usize],
    (cuts, clips): (&[Footage], &[Footage]),
    length: impl Fn(usize) -> Option<f64>,
) -> Vec<DrawnJoin> {
    let total: f64 = parts.iter().map(|(_, seconds)| seconds).sum();
    joins
        .transitions
        .iter()
        .filter_map(|transition| {
            let animation = transition.animation?;
            let seconds = length(animation)?;
            let at = part_at(transition.into, parts, inserts, cuts, clips).filter(|&at| at > 0)?;
            let join: f64 = parts[..at].iter().map(|(_, seconds)| seconds).sum();
            let start = transition
                .start_ms
                .map_or(join - seconds / 2.0, |ms| join + f64::from(ms) / 1000.0);
            Some(DrawnJoin {
                animation,
                start: start.min(total - seconds).max(0.0),
            })
        })
        .collect()
}

impl Plan {
    /// The runs of parts that are rendered together: those joined by transitions, and the first
    /// or last part when it fades. Every other part is copied as it was rendered.
    pub(crate) fn groups(&self) -> Vec<Range<usize>> {
        let count = self.seconds.len() + 1;
        let mut groups: Vec<Range<usize>> = Vec::new();
        let mut start = 0;
        for at in 0..count {
            let joined = self.seconds.get(at).is_some_and(|&seconds| seconds > 0.0);
            if !joined {
                let alone = start == at;
                let fades =
                    (at == 0 && self.fade_in > 0.0) || (at + 1 == count && self.fade_out > 0.0);
                if !alone || fades {
                    groups.push(start..at + 1);
                }
                start = at + 1;
            }
        }
        groups
    }

    /// The seconds of transition into part `at` and out of it.
    pub(crate) fn around(&self, at: usize) -> (f64, f64) {
        (
            at.checked_sub(1)
                .and_then(|join| self.seconds.get(join))
                .copied()
                .unwrap_or(0.0),
            self.seconds.get(at).copied().unwrap_or(0.0),
        )
    }
}

/// The transitions an agent may ask for between parts of a footage video; `none` keeps the
/// straight cut under an animation.
const KINDS: [&str; 7] = ["none", "fade", "push", "zoom", "blur", "cube", "flip"];

/// Adds transitions and fades from and to black to an agent's answer schema. `animations` is how
/// many animations the agent may draw over a join, or `None` when it may also design new ones.
pub(crate) fn with_schema(mut schema: Value, animations: Option<usize>) -> Value {
    let animation = match animations {
        Some(0) => json!({"type": "null"}),
        Some(count) => json!({"type": ["integer", "null"], "minimum": 0, "maximum": count - 1}),
        None => json!({"type": ["integer", "null"], "minimum": 0}),
    };
    schema["properties"]["transitions"] = json!({"type": "array", "items": {
        "type": "object", "additionalProperties": false,
        "required": ["into", "kind", "seconds", "animation", "startSeconds"],
        "properties": {
            "into": {
                "type": "object", "additionalProperties": false,
                "required": ["of", "index"],
                "properties": {
                    "of": {"enum": ["cut", "animation"]},
                    "index": {"type": "integer", "minimum": 0},
                },
            },
            "kind": {"enum": KINDS},
            "seconds": {"type": ["number", "null"], "minimum": 0.1, "maximum": 3},
            "animation": animation,
            "startSeconds": {"type": ["number", "null"], "minimum": -10, "maximum": 10},
        },
    }});
    for key in ["fadeFromBlackSeconds", "fadeToBlackSeconds"] {
        schema["properties"][key] = json!({"type": ["number", "null"], "minimum": 0, "maximum": 3});
    }
    if let Some(required) = schema["required"].as_array_mut() {
        required.extend([
            json!("transitions"),
            json!("fadeFromBlackSeconds"),
            json!("fadeToBlackSeconds"),
        ]);
    }
    schema
}

/// What the agent is told about transitions.
pub(crate) const GUIDE: &str = "\n\nCuts join with a straight cut unless you add a transition in \
    transitions, named by the part it leads into: a cut (index counts your cuts from 0) or a \
    full-screen animation (index counts your inserts from 0). Kinds: fade (a dissolve), push, \
    zoom, blur, cube (both parts turn as faces of a cube) and flip (a card turning over). Leave \
    seconds null for the kind's own length; it is shortened to fit short parts. A transition \
    overlaps the two parts around their join and never changes when a part starts, and the sound \
    keeps its straight cut. Use them with intent: straight cuts keep pace and suit most joins, a \
    dissolve marks time passing or a change of place, a 3D turn a new chapter. Set \
    fadeFromBlackSeconds and fadeToBlackSeconds to open or close the video on black, picture and \
    sound together, or leave them null. Return an empty list when straight cuts are right. \
    \n\nA transition can also draw one of your animations over the join (animation, numbered as \
    for inserts and overlays; null for none). Only its layers are drawn, never its background \
    colour, so both parts show around and through it: a shape that sweeps across and covers the \
    frame at the join, a wipe of tiles, light leaks or a graphic that carries one shot into the \
    next. It plays over the straight cut with kind none, or over a built-in kind such as fade. \
    startSeconds is when it starts, from the join (negative is before it); null centres it on \
    the join. Draw animations designed as transitions over joins this way, never as full-screen \
    inserts. To let the video wait while one plays, hold a frame with a freeze at the end of the \
    cut before the join or at the start of the cut after it.";

/// Records the agent's transitions and fades in `edit`, keeping those into parts the edit kept.
/// `cuts` maps the agent's cut numbers to the edit's and `inserts` its insert numbers; an
/// animation drawn over a join must be one of the edit's `animations`.
pub(crate) fn place(
    edit: &mut Value,
    answer: &Value,
    cuts: &[usize],
    inserts: &[Option<usize>],
    animations: usize,
) {
    let transitions: Vec<Value> = answer["transitions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let index = entry["into"]["index"].as_u64()? as usize;
            let into = match entry["into"]["of"].as_str()? {
                "cut" => {
                    json!({"of": "cut", "index": cuts.iter().position(|&origin| origin == index)?})
                }
                "animation" => json!({"of": "insert", "index": (*inserts.get(index)?)?}),
                _ => return None,
            };
            let kind = entry["kind"].as_str().filter(|kind| KINDS.contains(kind))?;
            let ms = match &entry["seconds"] {
                Value::Null => Value::Null,
                seconds => {
                    let seconds = seconds.as_f64().filter(|seconds| seconds.is_finite())?;
                    json!((seconds.clamp(0.1, 3.0) * 1000.0).round() as u32)
                }
            };
            let animation = entry["animation"]
                .as_u64()
                .map(|index| index as usize)
                .filter(|&index| index < animations);
            if kind == "none" && animation.is_none() {
                return None;
            }
            let mut placed = json!({"into": into, "kind": kind, "ms": ms});
            if let Some(animation) = animation {
                placed["animation"] = json!(animation);
                if let Some(seconds) = entry["startSeconds"].as_f64().filter(|at| at.is_finite()) {
                    placed["start_ms"] =
                        json!((seconds.clamp(-10.0, 10.0) * 1000.0).round() as i32);
                }
            }
            Some(placed)
        })
        .collect();
    if !transitions.is_empty() {
        edit["transitions"] = json!(transitions);
    }
    for (key, field) in [
        ("fadeFromBlackSeconds", "fade_in_ms"),
        ("fadeToBlackSeconds", "fade_out_ms"),
    ] {
        if let Some(seconds) = answer[key].as_f64().filter(|seconds| *seconds > 0.0) {
            edit[field] = json!((seconds.min(3.0) * 1000.0).round() as u32);
        }
    }
}

/// An edit's transitions and fades as the agent writes them, for a revision's earlier cuts.
pub(crate) fn for_agent(edit: &Value) -> Value {
    let joins = read(edit).unwrap_or_default();
    let seconds = |ms: u32| (ms > 0).then(|| f64::from(ms) / 1000.0);
    json!({
        "transitions": joins.transitions.iter().map(|transition| {
            let (of, index) = match transition.into {
                Into::Cut(index) => ("cut", index),
                Into::Insert(index) => ("animation", index),
            };
            json!({"into": {"of": of, "index": index}, "kind": transition.kind,
                   "seconds": transition.ms.map(|ms| f64::from(ms) / 1000.0),
                   "animation": transition.animation,
                   "startSeconds": transition.start_ms.map(|ms| f64::from(ms) / 1000.0)})
        }).collect::<Vec<_>>(),
        "fadeFromBlackSeconds": seconds(joins.fade_in_ms),
        "fadeToBlackSeconds": seconds(joins.fade_out_ms),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fade_into(into: Into, ms: Option<u32>) -> PartTransition {
        PartTransition {
            into,
            kind: Transition::Fade,
            ms,
            animation: None,
            start_ms: None,
        }
    }

    #[test]
    fn transitions_land_on_the_joins_they_name() {
        // An intro card, three cuts (the second follows on from the first) and an end card.
        let parts = [
            (PartKind::Insert { before_cut: 0 }, 2.0),
            (PartKind::Cut(0), 5.0),
            (PartKind::Cut(1), 0.5),
            (PartKind::Cut(2), 6.0),
            (PartKind::Insert { before_cut: 3 }, 3.0),
        ];
        let cuts = [(7, 0, 5000), (7, 5000, 5500), (7, 9000, 15000)];
        // A cut that comes back to its footage within the transition counts as following on.
        let near = [(7, 0, 5000), (7, 5300, 5800), (7, 9000, 15000)];
        let close = plan(
            &Joins {
                transitions: vec![fade_into(Into::Cut(1), None)],
                ..Joins::default()
            },
            &parts,
            &[0, 3],
            &near,
            &near,
        );
        assert_eq!(close.seconds[1], 0.0);
        let joins = Joins {
            transitions: vec![
                fade_into(Into::Cut(0), None),
                fade_into(Into::Cut(1), None),
                fade_into(Into::Cut(2), Some(1000)),
                PartTransition {
                    into: Into::Insert(1),
                    kind: Transition::Cube,
                    ms: None,
                    animation: None,
                    start_ms: None,
                },
                fade_into(Into::Insert(0), None),
            ],
            fade_in_ms: 800,
            fade_out_ms: 5000,
        };
        let plan = plan(&joins, &parts, &[0, 3], &cuts, &cuts);
        assert_eq!(
            plan.seconds[0],
            14.0 / 30.0,
            "half a second, in even frames"
        );
        assert_eq!(
            plan.seconds[1], 0.0,
            "the second cut follows on in the same footage"
        );
        assert!(
            (plan.seconds[2] - 0.2).abs() < 0.001,
            "half of the half-second cut, in even frames"
        );
        assert_eq!(plan.seconds[3], 0.8);
        assert_eq!(plan.kinds[3], Transition::Cube);
        assert_eq!(
            (plan.fade_in, plan.fade_out),
            (0.8, 3.0),
            "a fade fits its part"
        );
        assert_eq!(plan.groups(), [0..2, 2..5]);
        assert_eq!(plan.around(2), (0.0, plan.seconds[2]));
    }

    #[test]
    fn a_format_that_cuts_its_own_way_keeps_straight_cuts() {
        let parts = [(PartKind::Cut(0), 4.0), (PartKind::Cut(1), 4.0)];
        let cuts = [(7, 0, 4000), (7, 9000, 13000)];
        let portrait = [(7, 0, 4000), (7, 10000, 14000)];
        let joins = Joins {
            transitions: vec![fade_into(Into::Cut(1), None)],
            ..Joins::default()
        };
        let plan = plan(&joins, &parts, &[], &cuts, &portrait);
        assert_eq!(plan.seconds, [0.0]);
        assert!(plan.groups().is_empty());
    }

    #[test]
    fn the_agent_names_parts_by_its_own_numbers() {
        let answer = json!({
            "transitions": [
                {"into": {"of": "cut", "index": 2}, "kind": "fade", "seconds": null},
                {"into": {"of": "cut", "index": 1}, "kind": "push", "seconds": 0.4},
                {"into": {"of": "animation", "index": 1}, "kind": "cube", "seconds": 9},
                {"into": {"of": "animation", "index": 0}, "kind": "spin", "seconds": null}],
            "fadeFromBlackSeconds": null, "fadeToBlackSeconds": 1.2});
        let mut edit = json!({});
        // The agent's cut 1 was dropped; its second insert is the edit's first.
        place(&mut edit, &answer, &[0, 2], &[None, Some(0)], 0);
        assert_eq!(
            edit,
            json!({"transitions": [
                    {"into": {"of": "cut", "index": 1}, "kind": "fade", "ms": null},
                    {"into": {"of": "insert", "index": 0}, "kind": "cube", "ms": 3000}],
                   "fade_out_ms": 1200})
        );
        let joins = read(&edit).unwrap();
        assert_eq!(joins.transitions[1].into, Into::Insert(0));
        assert_eq!((joins.fade_in_ms, joins.fade_out_ms), (0, 1200));
        assert_eq!(
            for_agent(&edit)["transitions"][1]["into"],
            json!({"of": "animation", "index": 0})
        );
        assert!(read(&json!({"fade_in_ms": 99999})).is_err());
        assert!(read(&json!({})).unwrap().is_empty());
    }

    #[test]
    fn animations_are_drawn_over_the_joins_they_name() {
        let answer = json!({"transitions": [
            {"into": {"of": "cut", "index": 1}, "kind": "none", "seconds": null,
             "animation": 0, "startSeconds": null},
            {"into": {"of": "cut", "index": 2}, "kind": "fade", "seconds": null,
             "animation": 1, "startSeconds": -0.25},
            {"into": {"of": "cut", "index": 3}, "kind": "none", "seconds": null,
             "animation": 7, "startSeconds": null},
            {"into": {"of": "animation", "index": 0}, "kind": "none", "seconds": null,
             "animation": null, "startSeconds": 1}]});
        let mut edit = json!({});
        place(&mut edit, &answer, &[0, 1, 2, 3], &[Some(0)], 2);
        assert_eq!(
            edit["transitions"],
            json!([
                {"into": {"of": "cut", "index": 1}, "kind": "none", "ms": null, "animation": 0},
                {"into": {"of": "cut", "index": 2}, "kind": "fade", "ms": null, "animation": 1,
                 "start_ms": -250}]),
            "an unknown animation, or a straight cut drawing none, places nothing"
        );
        let joins = read(&edit).unwrap();
        assert_eq!(
            for_agent(&edit)["transitions"][1],
            json!({"into": {"of": "cut", "index": 2}, "kind": "fade", "seconds": null,
                   "animation": 1, "startSeconds": -0.25})
        );
        // Cuts 0 and 1 follow on in the same footage, which a built-in transition skips.
        let parts = [
            (PartKind::Cut(0), 4.0),
            (PartKind::Cut(1), 3.0),
            (PartKind::Cut(2), 5.0),
        ];
        let cuts = [(7, 0, 4000), (7, 4000, 7000), (8, 0, 5000)];
        let plan = plan(&joins, &parts, &[], &cuts, &cuts);
        assert_eq!(plan.seconds[0], 0.0);
        let lengths = [1.0, 2.0];
        let placed = drawn(&joins, &parts, &[], (&cuts, &cuts), |index| {
            lengths.get(index).copied()
        });
        assert_eq!(
            placed,
            [
                DrawnJoin {
                    animation: 0,
                    start: 3.5
                },
                DrawnJoin {
                    animation: 1,
                    start: 6.75
                },
            ]
        );
        // An animation near the start or end of the video stays inside it.
        let early = Joins {
            transitions: vec![PartTransition {
                start_ms: Some(-9000),
                ..joins.transitions[0]
            }],
            ..Joins::default()
        };
        assert_eq!(
            drawn(&early, &parts, &[], (&cuts, &cuts), |_| Some(1.0))[0].start,
            0.0
        );
        let late = Joins {
            transitions: vec![PartTransition {
                start_ms: Some(9000),
                ..joins.transitions[0]
            }],
            ..Joins::default()
        };
        assert_eq!(
            drawn(&late, &parts, &[], (&cuts, &cuts), |_| Some(1.0))[0].start,
            11.0
        );
        assert!(
            read(&json!({"transitions": [{"into": {"of": "cut", "index": 1},
            "kind": "none", "ms": null, "animation": 0, "start_ms": 20000}]}))
            .is_err()
        );
        let schema = with_schema(json!({"properties": {}, "required": []}), Some(0));
        assert_eq!(
            schema["properties"]["transitions"]["items"]["properties"]["animation"],
            json!({"type": "null"})
        );
    }
}
