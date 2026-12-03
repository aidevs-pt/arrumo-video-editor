//! How a footage cut plays in time: faster or slower from a source moment on, eased in steps
//! for a ramp, backwards, or held still on a frame. The cut's picture and sound are retimed in
//! its own render, frame and sample exact, so the rest of the video only sees a part of another
//! length. Sound keeps its pitch between half and double speed and is silent otherwise, and
//! while reversed or held.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Speeds a cut may play at, in percent.
const SPEED_RANGE: std::ops::RangeInclusive<u16> = 25..=400;
/// Speeds at which the cut's own sound is kept, in percent.
const HEARD_RANGE: std::ops::RangeInclusive<u16> = 50..=200;
const MAX_CHANGES: usize = 4;
const MAX_FREEZES: usize = 2;
/// The longest hold of a frozen frame, in milliseconds.
const LONGEST_HOLD: u32 = 5000;
const SHORTEST_HOLD: u32 = 200;
/// The longest cut that may play backwards, in milliseconds: reversing keeps all its frames in
/// memory at once.
const LONGEST_REVERSE: u32 = 3000;
/// Source milliseconds each step of a ramp plays, and the number of steps.
const RAMP_STEP_MS: u32 = 120;
const RAMP_STEPS: u32 = 3;
/// The shortest stretch of source a speed may cover.
const SHORTEST_SECTION_MS: u32 = 100;
const FRAME_RATE: f64 = 30.0;
const SAMPLE_RATE: f64 = 48_000.0;

/// From `from_ms` in the source, the cut plays at `percent`; `ramp` eases into it in steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct SpeedChange {
    pub from_ms: u32,
    pub percent: u16,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ramp: bool,
}

/// The frame at `at_ms` in the source held still for `hold_ms`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct Freeze {
    pub at_ms: u32,
    pub hold_ms: u32,
}

/// A cut's timing. Without one the cut plays as recorded.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct Timing {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub speeds: Vec<SpeedChange>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reverse: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub freezes: Vec<Freeze>,
}

/// One stretch of the played cut.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Piece {
    /// Source seconds from the cut's start, played at `speed` (1 is as recorded).
    Play { from: f64, to: f64, speed: f64 },
    /// The frame at `at` source seconds from the cut's start, held.
    Hold { at: f64, seconds: f64 },
    /// The whole cut backwards at `speed`.
    Reverse { length: f64, speed: f64 },
}

impl Timing {
    pub(crate) fn is_plain(&self) -> bool {
        *self == Self::default()
    }

    /// The cut's pieces in playing order, for a cut from `start_ms` to `end_ms` of its source.
    fn pieces(&self, start_ms: u32, end_ms: u32) -> Vec<Piece> {
        let seconds = |ms: u32| f64::from(ms.saturating_sub(start_ms)) / 1000.0;
        let length = seconds(end_ms);
        if self.reverse {
            let speed = self
                .speeds
                .first()
                .map_or(1.0, |change| f64::from(change.percent) / 100.0);
            return vec![Piece::Reverse { length, speed }];
        }
        // Where each speed starts, with the steps of each ramp before it.
        let mut starts: Vec<(u32, f64)> = vec![(start_ms, 1.0)];
        for change in &self.speeds {
            let previous = starts.last().map_or(1.0, |(_, speed)| *speed);
            let target = f64::from(change.percent) / 100.0;
            let mut at = change.from_ms;
            if change.ramp {
                for step in 1..=RAMP_STEPS {
                    let share = f64::from(step) / f64::from(RAMP_STEPS + 1);
                    starts.push((at, previous * (target / previous).powf(share)));
                    at += RAMP_STEP_MS;
                }
            }
            starts.push((at, target));
        }
        let mut cuts: Vec<(f64, f64)> = starts
            .iter()
            .map(|(at, speed)| (seconds((*at).clamp(start_ms, end_ms)), *speed))
            .collect();
        cuts.dedup_by(|later, earlier| {
            (later.0 - earlier.0).abs() < 1e-9 && {
                earlier.1 = later.1;
                true
            }
        });
        let mut holds: Vec<(f64, f64)> = self
            .freezes
            .iter()
            .map(|freeze| {
                (
                    seconds(freeze.at_ms.clamp(start_ms, end_ms)),
                    f64::from(freeze.hold_ms) / 1000.0,
                )
            })
            .collect();
        holds.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut pieces = Vec::new();
        let mut moments: Vec<f64> = cuts.iter().map(|(at, _)| *at).collect();
        moments.extend(holds.iter().map(|(at, _)| *at));
        moments.push(length);
        moments.sort_by(f64::total_cmp);
        moments.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
        let speed_at = |at: f64| {
            cuts.iter()
                .take_while(|(from, _)| *from <= at + 1e-9)
                .last()
                .map_or(1.0, |(_, speed)| *speed)
        };
        let mut from = 0.0;
        for to in moments {
            for (at, hold) in holds.iter().filter(|(at, _)| (*at - from).abs() < 1e-9) {
                pieces.push(Piece::Hold {
                    at: *at,
                    seconds: *hold,
                });
            }
            if to - from > 1e-9 {
                pieces.push(Piece::Play {
                    from,
                    to,
                    speed: speed_at(from),
                });
            }
            from = to;
        }
        for (at, hold) in holds.iter().filter(|(at, _)| (*at - length).abs() < 1e-9) {
            pieces.push(Piece::Hold {
                at: *at,
                seconds: *hold,
            });
        }
        pieces
    }

    /// Whole frames each piece plays, and their total.
    fn frames(pieces: &[Piece]) -> Vec<u32> {
        pieces
            .iter()
            .map(|piece| {
                let seconds = match *piece {
                    Piece::Play { from, to, speed } => (to - from) / speed,
                    Piece::Hold { seconds, .. } => seconds,
                    Piece::Reverse { length, speed } => length / speed,
                };
                ((seconds * FRAME_RATE).round() as u32).max(1)
            })
            .collect()
    }

    /// Seconds the cut plays, for a cut from `start_ms` to `end_ms` of its source.
    pub(crate) fn played_seconds(&self, start_ms: u32, end_ms: u32) -> f64 {
        if self.is_plain() {
            return f64::from(end_ms - start_ms) / 1000.0;
        }
        f64::from(
            Self::frames(&self.pieces(start_ms, end_ms))
                .iter()
                .sum::<u32>(),
        ) / FRAME_RATE
    }

    /// The filter graph that retimes a cut's picture from `[{video}]` and its sound from
    /// `[{audio}]` into `[{video_out}]` and `[{audio_out}]`. The picture must already be at the
    /// output's 30 frames a second, with its first frame at the cut's start.
    pub(crate) fn graph(
        &self,
        (start_ms, end_ms): (u32, u32),
        (video, audio): (&str, &str),
        (video_out, audio_out): (&str, &str),
        label: &str,
    ) -> String {
        let pieces = self.pieces(start_ms, end_ms);
        let frames = Self::frames(&pieces);
        let count = pieces.len();
        let mut graph = format!(
            "[{video}]split={count}{};[{audio}]aformat=sample_rates=48000:channel_layouts=stereo,asplit={count}{};",
            (0..count)
                .map(|n| format!("[{label}v{n}]"))
                .collect::<String>(),
            (0..count)
                .map(|n| format!("[{label}a{n}]"))
                .collect::<String>(),
        );
        let mut joined = String::new();
        for (n, (piece, frames)) in pieces.iter().zip(&frames).enumerate() {
            let samples = (f64::from(*frames) / FRAME_RATE * SAMPLE_RATE).round() as u64;
            // Exactly `frames` frames, the last one repeated when a retimed stretch falls short.
            let exact = format!(
                "fps=30,tpad=stop_mode=clone:stop=-1,trim=end_frame={frames},setpts=N/30/TB"
            );
            let silent = format!(
                "[{label}a{n}]anullsink;anullsrc=r=48000:cl=stereo,atrim=end_sample={samples}[{label}s{n}];"
            );
            match *piece {
                Piece::Play { from, to, speed } => {
                    graph.push_str(&format!(
                        "[{label}v{n}]trim=start={from:.4}:end={to:.4},setpts=(PTS-STARTPTS)/{speed:.5},{exact}[{label}p{n}];"
                    ));
                    let percent = (speed * 100.0).round() as u16;
                    if HEARD_RANGE.contains(&percent) {
                        let tempo = if (speed - 1.0).abs() < 1e-6 {
                            String::new()
                        } else {
                            format!(",atempo={speed:.5}")
                        };
                        graph.push_str(&format!(
                            "[{label}a{n}]atrim=start={from:.4}:end={to:.4},asetpts=PTS-STARTPTS{tempo},\
                             apad=whole_len={samples},atrim=end_sample={samples}[{label}s{n}];"
                        ));
                    } else {
                        graph.push_str(&silent);
                    }
                }
                Piece::Hold { at, .. } => {
                    graph.push_str(&format!(
                        "[{label}v{n}]trim=start={:.4},setpts=PTS-STARTPTS,trim=end_frame=1,{exact}[{label}p{n}];",
                        at.min((f64::from(end_ms - start_ms) / 1000.0 - 1.0 / FRAME_RATE).max(0.0)),
                    ));
                    graph.push_str(&silent);
                }
                Piece::Reverse { length, speed } => {
                    graph.push_str(&format!(
                        "[{label}v{n}]trim=end={length:.4},setpts=PTS-STARTPTS,reverse,setpts=(PTS-STARTPTS)/{speed:.5},{exact}[{label}p{n}];"
                    ));
                    graph.push_str(&silent);
                }
            }
            joined.push_str(&format!("[{label}p{n}][{label}s{n}]"));
        }
        graph.push_str(&format!(
            "{joined}concat=n={count}:v=1:a=1[{video_out}][{audio_out}]"
        ));
        graph
    }
}

/// Each of the edit's cuts' timing, in the edit's order.
pub(crate) fn read(edit: &Value) -> Vec<Timing> {
    edit["cuts"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|cut| {
            cut.get("timing")
                .and_then(|timing| serde_json::from_value(timing.clone()).ok())
                .unwrap_or_default()
        })
        .collect()
}

/// The timing of each cut a format plays. Only the edit's own cuts are retimed; a format that cuts
/// the video its own way plays its cuts as recorded.
pub(crate) fn for_clips(
    cuts: &[crate::soundtrack::Footage],
    timings: &[Timing],
    clips: &[crate::soundtrack::Footage],
) -> Vec<Timing> {
    clips
        .iter()
        .enumerate()
        .map(|(index, clip)| {
            (cuts.get(index) == Some(clip))
                .then(|| timings.get(index).cloned())
                .flatten()
                .unwrap_or_default()
        })
        .collect()
}

/// A cut's timing from the agent's answer, kept within range and within the cut from `start` to
/// `end` seconds of its source. `None` when the cut plays as recorded.
pub(crate) fn from_answer(answer: Option<&Value>, start: f64, end: f64) -> Option<Timing> {
    let answer = answer.filter(|answer| answer.is_object())?;
    let number = |value: &Value| value.as_f64().filter(|value| value.is_finite());
    let (start_ms, end_ms) = (
        (start * 1000.0).round() as u32,
        (end * 1000.0).round() as u32,
    );
    let ms = |seconds: f64| ((seconds * 1000.0).round().max(0.0) as u32).clamp(start_ms, end_ms);
    let mut speeds: Vec<SpeedChange> = answer["speeds"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|change| {
            let percent = ((number(&change["speed"])? * 100.0).round() as u16)
                .clamp(*SPEED_RANGE.start(), *SPEED_RANGE.end());
            Some(SpeedChange {
                from_ms: ms(number(&change["fromSeconds"])?),
                percent,
                ramp: change["ramp"] == json!(true),
            })
        })
        .collect();
    speeds.sort_by_key(|change| change.from_ms);
    // Each speed covers a stretch long enough to see, with room for its ramp.
    let mut kept: Vec<SpeedChange> = Vec::new();
    for change in speeds {
        let room = |change: &SpeedChange| {
            change.from_ms
                + if change.ramp {
                    RAMP_STEP_MS * RAMP_STEPS
                } else {
                    0
                }
                + SHORTEST_SECTION_MS
        };
        let fits =
            room(&change) <= end_ms && kept.last().is_none_or(|last| change.from_ms >= room(last));
        if fits && kept.last().map_or(100, |last| last.percent) != change.percent {
            kept.push(change);
        }
    }
    kept.truncate(MAX_CHANGES);
    let mut freezes: Vec<Freeze> = answer["freezes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|freeze| {
            let hold = (number(&freeze["holdSeconds"])? * 1000.0).round();
            Some(Freeze {
                at_ms: ms(number(&freeze["atSeconds"])?),
                hold_ms: (hold.max(0.0) as u32).min(LONGEST_HOLD),
            })
        })
        .filter(|freeze| freeze.hold_ms >= SHORTEST_HOLD)
        .collect();
    freezes.sort_by_key(|freeze| freeze.at_ms);
    freezes.dedup_by_key(|freeze| freeze.at_ms);
    freezes.truncate(MAX_FREEZES);
    let reverse = answer["reverse"] == json!(true) && end_ms - start_ms <= LONGEST_REVERSE;
    let timing = if reverse {
        // Played backwards, a cut keeps one speed and holds no frame.
        Timing {
            speeds: kept
                .first()
                .map(|change| SpeedChange {
                    from_ms: start_ms,
                    ramp: false,
                    ..*change
                })
                .into_iter()
                .collect(),
            reverse,
            freezes: Vec::new(),
        }
    } else {
        Timing {
            speeds: kept,
            reverse,
            freezes,
        }
    };
    (!timing.is_plain()).then_some(timing)
}

/// A cut's timing as the agent writes it, to show it an earlier edit.
pub(crate) fn for_agent(timing: &Timing) -> Value {
    let seconds = |ms: u32| f64::from(ms) / 1000.0;
    json!({
        "speeds": timing.speeds.iter().map(|change| json!({
            "fromSeconds": seconds(change.from_ms),
            "speed": f64::from(change.percent) / 100.0,
            "ramp": change.ramp,
        })).collect::<Vec<_>>(),
        "reverse": timing.reverse,
        "freezes": timing.freezes.iter().map(|freeze| json!({
            "atSeconds": seconds(freeze.at_ms),
            "holdSeconds": seconds(freeze.hold_ms),
        })).collect::<Vec<_>>(),
    })
}

/// Lets the agent retime each cut.
pub(crate) fn with_schema(mut schema: Value) -> Value {
    let number = |minimum: f64, maximum: f64| json!({"type": "number", "minimum": minimum, "maximum": maximum});
    let timing = json!({
        "type": ["object", "null"],
        "additionalProperties": false,
        "required": ["speeds", "reverse", "freezes"],
        "properties": {
            "speeds": {"type": "array", "maxItems": MAX_CHANGES, "items": {
                "type": "object", "additionalProperties": false,
                "required": ["fromSeconds", "speed", "ramp"],
                "properties": {
                    "fromSeconds": number(0.0, 86_400.0),
                    "speed": number(0.25, 4.0),
                    "ramp": {"type": "boolean"},
                },
            }},
            "reverse": {"type": "boolean"},
            "freezes": {"type": "array", "maxItems": MAX_FREEZES, "items": {
                "type": "object", "additionalProperties": false,
                "required": ["atSeconds", "holdSeconds"],
                "properties": {
                    "atSeconds": number(0.0, 86_400.0),
                    "holdSeconds": number(0.2, 5.0),
                },
            }},
        },
    });
    let cut = &mut schema["properties"]["cuts"]["items"];
    if cut.is_object() {
        cut["properties"]["timing"] = timing;
        if let Some(required) = cut["required"].as_array_mut() {
            required.push(json!("timing"));
        }
    }
    schema
}

/// What the agent is told about retiming cuts.
pub(crate) const GUIDE: &str = "\n\nA cut plays as recorded unless you give it a timing; leave \
    timing null for most cuts. In speeds, from fromSeconds in the clip the cut plays at speed \
    (0.25 to 4; 0.5 is slow motion, 2 is double speed) until the next change, and ramp eases into \
    it over about half a second instead of jumping. reverse plays a cut of at most 3 seconds \
    backwards at its first speed. freezes hold the frame at atSeconds for holdSeconds, such as on \
    a reaction or before a title. The cut's own sound keeps its pitch between half and double \
    speed and is silent otherwise, and while reversed or frozen, so lay music under such moments. \
    For an instant replay, repeat the moment as another cut, often slowed. A retimed cut plays \
    with a straight cut's sound at its joins (no J or L cut), and portrait cuts play it as \
    recorded.";

/// The edit's cuts as the agent is shown them again, with their timing as it writes it.
pub(crate) fn add_for_agent(cuts: &mut Value) {
    for cut in cuts.as_array_mut().into_iter().flatten() {
        if let Some(timing) = cut
            .get("timing")
            .and_then(|timing| serde_json::from_value::<Timing>(timing.clone()).ok())
        {
            cut["timing"] = for_agent(&timing);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_keep_their_ranges_and_plain_cuts_have_none() {
        let plain = json!({"speeds": [], "reverse": false, "freezes": []});
        assert_eq!(from_answer(Some(&plain), 2.0, 6.0), None);
        let answer = json!({
            "speeds": [
                {"fromSeconds": 3.0, "speed": 0.5, "ramp": true},
                {"fromSeconds": 3.2, "speed": 2.0, "ramp": false},
                {"fromSeconds": 4.0, "speed": 9.0, "ramp": false},
                {"fromSeconds": 5.95, "speed": 0.5, "ramp": false}
            ],
            "reverse": false,
            "freezes": [{"atSeconds": 9.0, "holdSeconds": 1.0}, {"atSeconds": 4.5, "holdSeconds": 0.1}]
        });
        let timing = from_answer(Some(&answer), 2.0, 6.0).unwrap();
        // The second change starts inside the first's ramp, the last leaves no room to see it.
        assert_eq!(
            timing.speeds,
            [
                SpeedChange {
                    from_ms: 3000,
                    percent: 50,
                    ramp: true
                },
                SpeedChange {
                    from_ms: 4000,
                    percent: 400,
                    ramp: false
                },
            ]
        );
        // The freeze past the cut holds its last frame; the short one is dropped.
        assert_eq!(
            timing.freezes,
            [Freeze {
                at_ms: 6000,
                hold_ms: 1000
            }]
        );
        assert_eq!(
            from_answer(Some(&for_agent(&timing)), 2.0, 6.0),
            Some(timing.clone())
        );
        let backwards = json!({"speeds": [{"fromSeconds": 3.0, "speed": 0.5, "ramp": true}],
            "reverse": true, "freezes": [{"atSeconds": 3.0, "holdSeconds": 1.0}]});
        assert_eq!(
            from_answer(Some(&backwards), 2.0, 5.0),
            Some(Timing {
                speeds: vec![SpeedChange {
                    from_ms: 2000,
                    percent: 50,
                    ramp: false
                }],
                reverse: true,
                freezes: Vec::new(),
            })
        );
        // Too long to hold in memory backwards.
        assert!(!from_answer(Some(&backwards), 2.0, 5.5).unwrap().reverse);
    }

    #[test]
    fn played_length_counts_each_speed_ramp_and_hold() {
        let timing = Timing {
            speeds: vec![
                SpeedChange {
                    from_ms: 1000,
                    percent: 50,
                    ramp: false,
                },
                SpeedChange {
                    from_ms: 2000,
                    percent: 200,
                    ramp: false,
                },
            ],
            reverse: false,
            freezes: vec![Freeze {
                at_ms: 1000,
                hold_ms: 500,
            }],
        };
        // 1 s as recorded, a 0.5 s hold, 1 s at half speed, 2 s at double.
        assert!((timing.played_seconds(0, 4000) - 4.5).abs() < 1e-9);
        assert_eq!(
            timing.pieces(0, 4000),
            [
                Piece::Play {
                    from: 0.0,
                    to: 1.0,
                    speed: 1.0
                },
                Piece::Hold {
                    at: 1.0,
                    seconds: 0.5
                },
                Piece::Play {
                    from: 1.0,
                    to: 2.0,
                    speed: 0.5
                },
                Piece::Play {
                    from: 2.0,
                    to: 4.0,
                    speed: 2.0
                },
            ]
        );
        let ramp = Timing {
            speeds: vec![SpeedChange {
                from_ms: 1000,
                percent: 25,
                ramp: true,
            }],
            ..Timing::default()
        };
        let pieces = ramp.pieces(0, 2000);
        assert_eq!(pieces.len(), 5);
        let speeds: Vec<f64> = pieces
            .iter()
            .map(|piece| match piece {
                Piece::Play { speed, .. } => *speed,
                _ => 0.0,
            })
            .collect();
        assert!(
            speeds.windows(2).all(|pair| pair[1] < pair[0]),
            "{speeds:?}"
        );
        assert!((speeds[4] - 0.25).abs() < 1e-9);
        assert_eq!(Timing::default().played_seconds(500, 2500), 2.0);
    }

    #[test]
    fn only_the_edits_own_cuts_are_retimed() {
        let slow = Timing {
            speeds: vec![SpeedChange {
                from_ms: 0,
                percent: 50,
                ramp: false,
            }],
            ..Timing::default()
        };
        let cuts = [(1, 0, 4000), (2, 0, 3000)];
        let timings = [slow.clone(), Timing::default()];
        assert_eq!(for_clips(&cuts, &timings, &cuts), timings);
        assert_eq!(
            for_clips(&cuts, &timings, &[(1, 500, 4000), (2, 0, 3000)]),
            [Timing::default(), Timing::default()]
        );
    }
}
