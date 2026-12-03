//! Answers to questions about a stretch of a video or a sound: where its pauses, scene changes
//! and musical beats fall, and how loud it is from second to second. FFmpeg measures pauses, scene
//! changes and loudness; beats are found from the sound's onsets, and none are given when the
//! tempo is unclear.

use std::{
    io::{self, Read},
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use serde::Serialize;

/// The longest stretch one question may cover, in seconds.
pub(crate) const LONGEST_SPAN: f64 = 180.0;
/// Sound quieter than this for at least `SHORTEST_PAUSE` seconds is a pause.
const PAUSE_FLOOR_DB: f64 = -35.0;
const SHORTEST_PAUSE: f64 = 0.25;
/// How different a frame must be from the one before to count as a new shot, from 0 to 1.
const SCENE_THRESHOLD: f64 = 0.3;
const MAX_ITEMS: usize = 200;
/// The most text one answer about what is said may hold.
const SAID_CHARS: usize = 6_000;
const BEAT_RATE: u32 = 11_025;
const BEAT_HOP: usize = 128;
/// Samples each loudness reading covers, about 46 ms.
const BEAT_WINDOW: usize = 512;
const TEMPO_RANGE: (f64, f64) = (60.0, 180.0);
/// How regular the onsets must be for a tempo to be given, from 0 to 1.
const BEAT_CONFIDENCE: f64 = 0.2;
/// How sharply the sound must rise on a beat: held notes that swell regularly have no beat.
const BEAT_STRENGTH: f64 = 1.0;
/// The longest one measurement may take before it is given up.
const MEASURE_TIME: Duration = Duration::from_secs(150);
/// How often a measurement says it is still working, so the run it serves keeps its claim.
const KEEP_ALIVE_EVERY: Duration = Duration::from_secs(5);

/// Called while a measurement runs; an error stops it.
pub(crate) type KeepAlive<'a> = &'a mut dyn FnMut() -> io::Result<()>;

/// Runs FFmpeg to the end, calling `keep_alive` along the way, and returns what it wrote to
/// standard output and standard error.
fn measure(command: &mut Command, keep_alive: KeepAlive<'_>) -> io::Result<(Vec<u8>, String)> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("No output"))?;
    let mut stderr = child
        .stderr
        .take()
        .ok_or_else(|| io::Error::other("No output"))?;
    let out = thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout.read_to_end(&mut bytes).map(|_| bytes)
    });
    let err = thread::spawn(move || {
        let mut text = String::new();
        let _ = stderr.read_to_string(&mut text);
        text
    });
    let started = Instant::now();
    let mut said = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break Ok(status);
        }
        let stop = if started.elapsed() > MEASURE_TIME {
            Some(io::Error::new(
                io::ErrorKind::TimedOut,
                "The measurement took too long",
            ))
        } else if said.elapsed() >= KEEP_ALIVE_EVERY {
            said = Instant::now();
            keep_alive().err()
        } else {
            None
        };
        if let Some(error) = stop {
            let _ = child.kill();
            let _ = child.wait();
            break Err(error);
        }
        thread::sleep(Duration::from_millis(50));
    };
    // A stopped measurement returns at once: on Windows its pipes can outlive FFmpeg when another
    // process inherited them, and the readers end on their own.
    let status = status?;
    let bytes = out
        .join()
        .map_err(|_panic| io::Error::other("The output was lost"))??;
    let text = err.join().unwrap_or_default();
    if !status.success() {
        return Err(io::Error::other("The media could not be read"));
    }
    Ok((bytes, text))
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub(crate) struct Span {
    pub start: f64,
    pub end: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct Beats {
    pub bpm: f64,
    pub confidence: f64,
    pub times: Vec<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct Loudness {
    /// Integrated loudness of the stretch in LUFS, if it has sound.
    pub integrated: Option<f64>,
    /// Short-term loudness at each whole second, in LUFS.
    pub per_second: Vec<(f64, f64)>,
}

/// `start` and `end` kept inside a medium of `length` seconds and at most `LONGEST_SPAN` apart.
pub(crate) fn clamp_span(start: f64, end: f64, length: f64) -> Option<Span> {
    if !(start.is_finite() && end.is_finite() && length.is_finite()) {
        return None;
    }
    let start = start.max(0.0).min(length);
    let end = end.min(length).min(start + LONGEST_SPAN);
    (start.is_finite() && end.is_finite() && end - start >= 0.1).then_some(Span { start, end })
}

fn round(seconds: f64) -> f64 {
    (seconds * 1000.0).round() / 1000.0
}

/// FFmpeg's error output after reading `span` of `path` through `filter`, as audio when `sound`.
fn analyse(
    path: &Path,
    span: Span,
    (sound, filter): (bool, &str),
    keep_alive: KeepAlive<'_>,
) -> io::Result<String> {
    let mut command = crate::quiet_command(crate::media_tools::ffmpeg());
    command
        .args([
            "-nostdin",
            "-hide_banner",
            "-v",
            "info",
            "-protocol_whitelist",
            "file",
        ])
        .args(["-ss", &format!("{:.3}", span.start), "-t"])
        .arg(format!("{:.3}", span.end - span.start))
        .arg("-i")
        .arg(path);
    if sound {
        command.args(["-vn", "-af", filter]);
    } else {
        command.args(["-an", "-vf", filter]);
    }
    command.args(["-f", "null", "-"]);
    measure(&mut command, keep_alive).map(|(_, text)| text)
}

fn value_after(line: &str, key: &str) -> Option<f64> {
    let rest = &line[line.find(key)? + key.len()..];
    rest.split(|c: char| c.is_whitespace() || c == '|')
        .find(|part| !part.is_empty())?
        .parse()
        .ok()
}

/// Stretches of the sound quieter than -35 dB for at least a quarter of a second.
pub(crate) fn pauses(path: &Path, span: Span, keep_alive: KeepAlive<'_>) -> io::Result<Vec<Span>> {
    let log = analyse(
        path,
        span,
        (
            true,
            &format!("silencedetect=noise={PAUSE_FLOOR_DB}dB:d={SHORTEST_PAUSE}"),
        ),
        keep_alive,
    )?;
    let mut pauses = Vec::new();
    let mut open = None;
    for line in log.lines() {
        if let Some(start) = value_after(line, "silence_start:") {
            open = Some(start);
        } else if let Some(end) = value_after(line, "silence_end:") {
            pauses.push(Span {
                start: round(span.start + open.take().unwrap_or(0.0).max(0.0)),
                end: round(span.start + end),
            });
        }
    }
    if let Some(start) = open {
        pauses.push(Span {
            start: round(span.start + start.max(0.0)),
            end: round(span.end),
        });
    }
    pauses.truncate(MAX_ITEMS);
    Ok(pauses)
}

/// Moments the picture changes to another shot, with how strong the change is.
pub(crate) fn scene_changes(
    path: &Path,
    span: Span,
    keep_alive: KeepAlive<'_>,
) -> io::Result<Vec<(f64, f64)>> {
    let log = analyse(
        path,
        span,
        (
            false,
            &format!("scale=160:-2,select='gt(scene,{SCENE_THRESHOLD})',metadata=print"),
        ),
        keep_alive,
    )?;
    let mut changes = Vec::new();
    let mut at = None;
    for line in log.lines() {
        if let Some(time) = value_after(line, "pts_time:") {
            at = Some(time);
        } else if let (Some(time), Some(score)) = (at, value_after(line, "lavfi.scene_score=")) {
            changes.push((round(span.start + time), (score * 100.0).round() / 100.0));
            at = None;
        }
    }
    changes.truncate(MAX_ITEMS);
    Ok(changes)
}

/// The stretch's integrated loudness and its short-term loudness at each whole second.
pub(crate) fn loudness(path: &Path, span: Span, keep_alive: KeepAlive<'_>) -> io::Result<Loudness> {
    let log = analyse(
        path,
        span,
        (true, "ebur128=metadata=1,ametadata=print"),
        keep_alive,
    )?;
    let mut per_second = Vec::new();
    let mut integrated = None;
    let mut at = None;
    let mut next_second = 1.0;
    for line in log.lines() {
        if let Some(time) = value_after(line, "pts_time:") {
            at = Some(time);
        } else if let Some(value) = value_after(line, "lavfi.r128.I=") {
            integrated = Some(value);
        } else if let (Some(time), Some(value)) = (at, value_after(line, "lavfi.r128.S="))
            && time + 1e-6 >= next_second
            && per_second.len() < MAX_ITEMS
        {
            per_second.push((round(span.start + time), (value * 10.0).round() / 10.0));
            next_second = time.floor() + 1.0;
        }
    }
    // Silence reads as -70 LUFS or lower: there is nothing to measure.
    let integrated = integrated
        .filter(|value: &f64| *value > -70.0)
        .map(|value| (value * 10.0).round() / 10.0);
    Ok(Loudness {
        integrated,
        per_second,
    })
}

/// The stretch's sound as mono samples at `BEAT_RATE`.
fn samples(path: &Path, span: Span, keep_alive: KeepAlive<'_>) -> io::Result<Vec<f32>> {
    let mut command = crate::quiet_command(crate::media_tools::ffmpeg());
    command
        .args(["-nostdin", "-v", "error", "-protocol_whitelist", "file"])
        .args(["-ss", &format!("{:.3}", span.start), "-t"])
        .arg(format!("{:.3}", span.end - span.start))
        .arg("-i")
        .arg(path)
        .args([
            "-vn",
            "-ac",
            "1",
            "-ar",
            &BEAT_RATE.to_string(),
            "-f",
            "f32le",
            "-",
        ]);
    let (bytes, _) = measure(&mut command, keep_alive)?;
    Ok(bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|bytes| f32::from_le_bytes(*bytes))
        .collect())
}

/// How strongly the sound starts something new at each hop: rises in its loudness and in its
/// brightness, with the slow swell of the music taken away.
fn onsets(samples: &[f32]) -> Vec<f64> {
    // Each hop's loudness and brightness over a window long enough to smooth away the beating
    // between held notes, which would otherwise read as a fast pulse.
    let level: Vec<f64> = samples
        .iter()
        .map(|sample| f64::from(*sample).powi(2))
        .collect();
    let bright: Vec<f64> = std::iter::once(0.0)
        .chain(
            samples
                .windows(2)
                .map(|pair| f64::from(pair[1] - pair[0]).powi(2)),
        )
        .collect();
    let summed = |values: &[f64]| {
        let mut running = vec![0.0];
        for value in values {
            running.push(running.last().copied().unwrap_or(0.0) + value);
        }
        running
    };
    let (level, bright) = (summed(&level), summed(&bright));
    let frames: Vec<(f64, f64)> = (0..samples.len() / BEAT_HOP)
        .map(|hop| {
            // The window ends with the hop, so a sound is heard in the hop it starts in.
            let to = ((hop + 1) * BEAT_HOP).min(samples.len());
            let from = to.saturating_sub(BEAT_WINDOW);
            let mean = |sums: &[f64]| (sums[to] - sums[from]) / (to - from).max(1) as f64;
            (
                (1.0 + 1e5 * mean(&level)).ln(),
                (1.0 + 1e5 * mean(&bright)).ln(),
            )
        })
        .collect();
    let rises: Vec<f64> = frames
        .windows(2)
        .map(|pair| (pair[1].0 - pair[0].0).max(0.0) + (pair[1].1 - pair[0].1).max(0.0))
        .collect();
    let reach = (0.25 * f64::from(BEAT_RATE) / BEAT_HOP as f64) as usize;
    (0..rises.len())
        .map(|at| {
            let around = &rises[at.saturating_sub(reach)..(at + reach + 1).min(rises.len())];
            (rises[at] - around.iter().sum::<f64>() / around.len() as f64).max(0.0)
        })
        .collect()
}

/// The beat of `onsets` from hop `0`: its period in hops, how regular it is, and its beats.
fn find_beats(onsets: &[f64]) -> Option<(f64, f64, Vec<f64>)> {
    let hop = BEAT_HOP as f64 / f64::from(BEAT_RATE);
    let lag = |bpm: f64| 60.0 / bpm / hop;
    let (shortest, longest) = (
        lag(TEMPO_RANGE.1).floor() as usize,
        lag(TEMPO_RANGE.0).ceil() as usize,
    );
    if onsets.len() < longest * 4 {
        return None;
    }
    let correlation = |lag: usize| {
        onsets
            .iter()
            .zip(&onsets[lag..])
            .map(|(a, b)| a * b)
            .sum::<f64>()
            / (onsets.len() - lag) as f64
    };
    let zero = correlation(0);
    if zero <= 1e-9 {
        return None;
    }
    // Tempos near 120 are likelier than their halves and doubles.
    let weighted = |lag: usize| {
        let bpm = 60.0 / (lag as f64 * hop);
        correlation(lag) * (-0.5 * ((bpm / 120.0).log2() / 1.2).powi(2)).exp()
    };
    let best = (shortest..=longest).max_by(|a, b| weighted(*a).total_cmp(&weighted(*b)))?;
    let (before, at, after) = (
        correlation(best - 1),
        correlation(best),
        correlation(best + 1),
    );
    let curve = before - 2.0 * at + after;
    let period = if curve < 0.0 {
        best as f64 + 0.5 * (before - after) / curve
    } else {
        best as f64
    };
    // How far the beat stands out from the onsets' correlation at every other tempo: noise
    // correlates about as well at any lag, a beat far better at its own.
    let mean = (shortest..=longest).map(correlation).sum::<f64>() / (longest - shortest + 1) as f64;
    let confidence = ((at - mean) / (zero - mean)).clamp(0.0, 1.0);
    if confidence < BEAT_CONFIDENCE {
        return None;
    }
    let near = |at: f64| {
        let index = at.round() as isize;
        (index - 1..=index + 1)
            .filter_map(|index| {
                usize::try_from(index)
                    .ok()
                    .and_then(|index| onsets.get(index))
            })
            .fold(0.0_f64, |most, value| most.max(*value))
    };
    let phase = (0..period.ceil() as usize)
        .map(|offset| offset as f64)
        .max_by(|a, b| {
            let score = |offset: f64| {
                (0..)
                    .map(|beat| offset + beat as f64 * period)
                    .take_while(|at| *at < onsets.len() as f64)
                    .map(near)
                    .sum::<f64>()
            };
            score(*a).total_cmp(&score(*b))
        })?;
    let beats: Vec<f64> = (0..)
        .map(|beat| phase + beat as f64 * period)
        .take_while(|at| *at < onsets.len() as f64)
        .map(|at| {
            // Each beat moves to the strongest onset within two hops of the grid.
            let index = at.round() as usize;
            (index.saturating_sub(2)..=(index + 2).min(onsets.len() - 1))
                .max_by(|a, b| onsets[*a].total_cmp(&onsets[*b]))
                .filter(|strongest| onsets[*strongest] > 0.0)
                .map_or(at, |strongest| strongest as f64)
        })
        .collect();
    let strength = beats.iter().map(|at: &f64| near(*at)).sum::<f64>() / beats.len().max(1) as f64;
    (strength >= BEAT_STRENGTH).then_some((period, confidence, beats))
}

/// The stretch's tempo and beat times, or `None` when it has no clear beat.
pub(crate) fn beats(
    path: &Path,
    span: Span,
    keep_alive: KeepAlive<'_>,
) -> io::Result<Option<Beats>> {
    let samples = samples(path, span, keep_alive)?;
    let hop = BEAT_HOP as f64 / f64::from(BEAT_RATE);
    // An onset at index i is the rise from hop i to hop i + 1.
    Ok(
        find_beats(&onsets(&samples)).map(|(period, confidence, beats)| Beats {
            bpm: (60.0 / (period * hop) * 10.0).round() / 10.0,
            confidence: (confidence * 100.0).round() / 100.0,
            times: beats
                .into_iter()
                .map(|at| round(span.start + (at + 1.0) * hop))
                .filter(|at| *at <= span.end)
                .take(MAX_ITEMS)
                .collect(),
        }),
    )
}

/// What can be asked about a stretch of a medium, by name.
pub const QUESTIONS: [&str; 5] = ["pauses", "sceneChanges", "beats", "loudness", "said"];

impl crate::WorkspaceStore {
    /// Answers the question `about` for `start` to `end` seconds of a workspace video or sound,
    /// as data for an agent or a person. The stretch is kept inside the medium and to
    /// `LONGEST_SPAN`. What is said comes from the footage's transcript.
    pub fn analyze_media(
        &self,
        database: &Path,
        workspace_id: i64,
        source: crate::FrameStripSource,
        about: &str,
        (start, end): (f64, f64),
    ) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
        let transcript = match source {
            crate::FrameStripSource::Asset(asset_id) if about == "said" => {
                self.source_transcript(workspace_id, asset_id)?
            }
            _ => None,
        };
        let path = self.analysis_source(database, workspace_id, source)?;
        Ok(analyze_media_while(
            &path,
            about,
            (start, end),
            transcript.as_ref(),
            &mut || Ok(()),
        )?)
    }
}

/// What is said in the stretch, as timed phrase lines from the transcript.
fn said(
    transcript: Option<&crate::source_transcripts::SourceTranscript>,
    span: Span,
) -> io::Result<serde_json::Value> {
    let transcript = transcript
        .ok_or_else(|| io::Error::other("Only footage with a transcript can say what is said"))?;
    let words: Vec<_> = transcript
        .words
        .iter()
        .filter(|word| word.end > span.start && word.start < span.end)
        .cloned()
        .collect();
    let lines = crate::source_transcripts::SourceTranscript {
        words,
        text: String::new(),
        ..transcript.clone()
    }
    .timed_lines(SAID_CHARS);
    Ok(serde_json::json!({"said": lines.lines().collect::<Vec<_>>()}))
}

/// `analyze_media`, calling `keep_alive` every few seconds while it measures.
pub(crate) fn analyze_media_while(
    path: &Path,
    about: &str,
    (start, end): (f64, f64),
    transcript: Option<&crate::source_transcripts::SourceTranscript>,
    keep_alive: KeepAlive<'_>,
) -> io::Result<serde_json::Value> {
    use serde_json::json;
    let length = crate::source_transcripts::media_duration(path)?;
    let span = clamp_span(start, end, length)
        .ok_or_else(|| io::Error::other("The stretch is outside the medium or too short"))?;
    let answer = match about {
        "pauses" => json!({"pauses": pauses(path, span, keep_alive)?}),
        "sceneChanges" => json!({"sceneChanges": scene_changes(path, span, keep_alive)?
            .iter().map(|(at, score)| json!({"at": at, "strength": score})).collect::<Vec<_>>()}),
        "beats" => match beats(path, span, keep_alive)? {
            Some(beats) => {
                json!({"bpm": beats.bpm, "confidence": beats.confidence, "beats": beats.times})
            }
            None => json!({"beats": [], "note": "No clear beat in this stretch."}),
        },
        "loudness" => {
            let level = loudness(path, span, keep_alive)?;
            json!({"integratedLufs": level.integrated, "shortTermLufsEachSecond": level.per_second
                .iter().map(|(at, lufs)| json!({"at": at, "lufs": lufs})).collect::<Vec<_>>()})
        }
        "said" => said(transcript, span)?,
        _ => {
            return Err(io::Error::other(
                "Ask about pauses, sceneChanges, beats, loudness or said",
            ));
        }
    };
    Ok(json!({"start": span.start, "end": span.end, "answer": answer}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make(path: &Path, args: &[&str]) -> bool {
        crate::quiet_command(crate::media_tools::ffmpeg())
            .args(["-v", "error"])
            .args(args)
            .arg(path)
            .status()
            .is_ok_and(|status| status.success())
    }

    /// Clicks at `bpm` from `first` seconds, over a quiet hum, for `seconds`.
    fn click_track(path: &Path, bpm: f64, first: f64, seconds: f64) -> bool {
        let period = 60.0 / bpm;
        let click = format!(
            "0.8*sin(2*PI*1500*t)*exp(-60*mod(t-{first}+{period}*100,{period}))*gte(t,{first})"
        );
        make(
            path,
            &[
                "-f",
                "lavfi",
                "-i",
                &format!("aevalsrc='{click}+0.05*sin(2*PI*110*t)':s=44100:d={seconds}"),
                "-y",
            ],
        )
    }

    #[test]
    fn spans_stay_inside_the_medium_and_are_capped() {
        assert_eq!(
            clamp_span(-3.0, 20.0, 10.0),
            Some(Span {
                start: 0.0,
                end: 10.0
            })
        );
        assert_eq!(
            clamp_span(5.0, 1000.0, 1000.0).map(|span| span.end),
            Some(5.0 + LONGEST_SPAN)
        );
        assert_eq!(clamp_span(9.95, 12.0, 10.0), None);
        assert_eq!(clamp_span(f64::NAN, 2.0, 10.0), None);
    }

    #[test]
    fn beats_follow_a_click_track_and_silence_has_none() {
        let dir = tempfile::tempdir().unwrap();
        let clicks = dir.path().join("clicks.wav");
        if !click_track(&clicks, 120.0, 0.25, 12.0) {
            eprintln!("FFmpeg is unavailable; skipping the beat check");
            return;
        }
        let found = beats(
            &clicks,
            Span {
                start: 2.0,
                end: 12.0,
            },
            &mut || Ok(()),
        )
        .unwrap()
        .unwrap();
        assert!((found.bpm - 120.0).abs() < 2.0, "{found:?}");
        // Clicks fall at 0.25 + k/2 seconds; each beat lands within 25 ms of one.
        assert!(found.times.len() >= 18, "{found:?}");
        for at in &found.times {
            let off = (at - 0.25).rem_euclid(0.5);
            assert!(off.min(0.5 - off) < 0.025, "{at} in {found:?}");
        }
        let slow = dir.path().join("slow.wav");
        assert!(click_track(&slow, 90.0, 0.1, 12.0));
        let found = beats(
            &slow,
            Span {
                start: 0.0,
                end: 12.0,
            },
            &mut || Ok(()),
        )
        .unwrap()
        .unwrap();
        assert!((found.bpm - 90.0).abs() < 2.0, "{found:?}");
        // Held notes that swell slowly have no beat, though the notes beat against each other.
        let chord = dir.path().join("chord.wav");
        assert!(make(
            &chord,
            &[
                "-f",
                "lavfi",
                "-i",
                "aevalsrc='0.2*sin(2*PI*220*t)*(0.6+0.4*sin(2*PI*0.5*t))+0.15*sin(2*PI*277.2*t)+0.12*sin(2*PI*329.6*t)':s=48000:d=20",
                "-y",
            ],
        ));
        assert_eq!(
            beats(
                &chord,
                Span {
                    start: 0.0,
                    end: 20.0
                },
                &mut || Ok(())
            )
            .unwrap(),
            None
        );
        // The same chord with a kick drum at 100 beats a minute and a hi-hat between kicks.
        let drums = dir.path().join("drums.wav");
        assert!(make(
            &drums,
            &[
                "-f",
                "lavfi",
                "-i",
                "aevalsrc='0.1*sin(2*PI*220*t)+0.08*sin(2*PI*277.2*t)+0.06*sin(2*PI*329.6*t)+0.7*sin(2*PI*60*t)*exp(-25*mod(t+0.6*100,0.6))+0.15*sin(2*PI*7000*t)*sin(2*PI*5300*t)*exp(-80*mod(t+0.3+0.6*100,0.6))':s=48000:d=20",
                "-y",
            ],
        ));
        let found = beats(
            &drums,
            Span {
                start: 0.0,
                end: 20.0,
            },
            &mut || Ok(()),
        )
        .unwrap()
        .unwrap();
        assert!((found.bpm - 100.0).abs() < 2.0, "{found:?}");
        let quiet = dir.path().join("quiet.wav");
        assert!(make(
            &quiet,
            &[
                "-f",
                "lavfi",
                "-i",
                "anullsrc=r=44100:cl=mono",
                "-t",
                "8",
                "-y"
            ]
        ));
        assert_eq!(
            beats(
                &quiet,
                Span {
                    start: 0.0,
                    end: 8.0
                },
                &mut || Ok(())
            )
            .unwrap(),
            None
        );
        let noise = dir.path().join("noise.wav");
        assert!(make(
            &noise,
            &[
                "-f",
                "lavfi",
                "-i",
                "anoisesrc=d=8:c=pink:a=0.3:seed=7",
                "-y"
            ]
        ));
        assert_eq!(
            beats(
                &noise,
                Span {
                    start: 0.0,
                    end: 8.0
                },
                &mut || Ok(())
            )
            .unwrap(),
            None
        );
    }

    #[test]
    fn pauses_scene_changes_and_loudness_are_measured() {
        let dir = tempfile::tempdir().unwrap();
        // Tone for 2 s, silence for 1 s, tone again; red for 2.5 s, then blue.
        let video = dir.path().join("video.mp4");
        if !make(
            &video,
            &[
                "-f",
                "lavfi",
                "-i",
                "color=c=red:s=320x180:r=30:d=2.5",
                "-f",
                "lavfi",
                "-i",
                "color=c=blue:s=320x180:r=30:d=3.5",
                "-f",
                "lavfi",
                "-i",
                "aevalsrc='0.3*sin(2*PI*440*t)*(lt(t,2)+gte(t,3))':s=48000:d=6",
                "-filter_complex",
                "[0:v][1:v]concat=n=2:v=1:a=0[v]",
                "-map",
                "[v]",
                "-map",
                "2:a",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-y",
            ],
        ) {
            eprintln!("FFmpeg is unavailable; skipping the analysis check");
            return;
        }
        let whole = Span {
            start: 0.0,
            end: 6.0,
        };
        let found = pauses(&video, whole, &mut || Ok(())).unwrap();
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(
            (found[0].start - 2.0).abs() < 0.08 && (found[0].end - 3.0).abs() < 0.08,
            "{found:?}"
        );
        // A stretch that starts later reports times in the video's own seconds.
        let later = pauses(
            &video,
            Span {
                start: 1.0,
                end: 6.0,
            },
            &mut || Ok(()),
        )
        .unwrap();
        assert!((later[0].start - 2.0).abs() < 0.08, "{later:?}");
        let changes = scene_changes(&video, whole, &mut || Ok(())).unwrap();
        assert_eq!(changes.len(), 1, "{changes:?}");
        assert!((changes[0].0 - 2.5).abs() < 0.05, "{changes:?}");
        let level = loudness(&video, whole, &mut || Ok(())).unwrap();
        let integrated = level.integrated.unwrap();
        assert!((-18.0..-8.0).contains(&integrated), "{level:?}");
        assert!(level.per_second.len() >= 4, "{level:?}");
        let quiet = dir.path().join("quiet.wav");
        assert!(make(
            &quiet,
            &[
                "-f",
                "lavfi",
                "-i",
                "anullsrc=r=48000:cl=mono",
                "-t",
                "4",
                "-y"
            ]
        ));
        assert_eq!(
            loudness(
                &quiet,
                Span {
                    start: 0.0,
                    end: 4.0
                },
                &mut || Ok(())
            )
            .unwrap()
            .integrated,
            None
        );
    }

    #[test]
    fn a_measurement_stops_when_its_run_does() {
        let dir = tempfile::tempdir().unwrap();
        if !make(
            &dir.path().join("probe.wav"),
            &["-f", "lavfi", "-i", "anullsrc", "-t", "0.1", "-y"],
        ) {
            return;
        }
        let mut command = crate::quiet_command(crate::media_tools::ffmpeg());
        command.args([
            "-v", "error", "-re", "-f", "lavfi", "-i", "anullsrc", "-t", "60", "-f", "null", "-",
        ]);
        let started = Instant::now();
        let mut calls = 0;
        let stopped = measure(&mut command, &mut || {
            calls += 1;
            Err(io::Error::other("The run was stopped"))
        });
        assert!(stopped.is_err());
        assert_eq!(calls, 1);
        assert!(
            started.elapsed() < KEEP_ALIVE_EVERY * 3,
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn what_is_said_comes_from_the_words_in_the_stretch() {
        let word = |text: &str, start: f64| crate::transcription::TranscriptWord {
            text: text.into(),
            start,
            end: start + 0.4,
            speaker_id: None,
        };
        let transcript = crate::source_transcripts::SourceTranscript {
            provider: "test".into(),
            language_code: "en".into(),
            text: "Hello there. Welcome back.".into(),
            words: vec![
                word("Hello", 0.0),
                word("there.", 0.5),
                word("Welcome", 3.0),
                word("back.", 3.5),
            ],
        };
        let found = said(
            Some(&transcript),
            Span {
                start: 2.9,
                end: 10.0,
            },
        )
        .unwrap();
        assert_eq!(
            found["said"],
            serde_json::json!(["[003.00-003.90] Welcome back."])
        );
        assert!(
            said(
                None,
                Span {
                    start: 0.0,
                    end: 1.0
                }
            )
            .is_err()
        );
    }
}
