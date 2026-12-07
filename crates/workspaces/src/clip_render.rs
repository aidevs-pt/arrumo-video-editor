use crate::{IoStep, Launch, Step};
use std::{
    error::Error,
    fs, io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::format_deliveries::read_settings;
use crate::motion_spec::{
    MotionSpec, overlay_graph, render_spec, render_spec_with_audio, run_ffmpeg,
};
use crate::{
    GenerationPlan, ProductionStage, WorkspaceStore, asset_path, asset_root, delivery_directory,
};

#[derive(Deserialize)]
struct RenderInputs {
    draft: DraftInputs,
    formats: Vec<RenderOutput>,
    preview_settings: Option<FrozenPreviewSettings>,
}

#[derive(Deserialize)]
struct FrozenPreviewSettings {
    effective_max_edge: u32,
}

#[derive(Deserialize)]
struct DraftInputs {
    source_ids: Vec<i64>,
}

#[derive(Deserialize)]
struct RenderOutput {
    format: Dimensions,
}

#[derive(Clone, Deserialize)]
struct Dimensions {
    id: i64,
    width: u32,
    height: u32,
}

impl Dimensions {
    fn scale_preview(&mut self, max_edge: u32) {
        let longest = self.width.max(self.height);
        if longest > max_edge {
            // Even sizes: FFmpeg rounds subsampled video to even rows and columns when scaling.
            let scale = |edge| {
                ((u64::from(edge) * u64::from(max_edge) / u64::from(longest)).max(2) & !1) as u32
            };
            self.width = scale(self.width);
            self.height = scale(self.height);
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
pub(crate) struct PreviewCut {
    asset_id: i64,
    start_ms: u32,
    end_ms: u32,
    #[serde(default)]
    grade: Option<Grade>,
    /// How the cut sits in a frame of another shape. Edits made before framing existed have
    /// none and keep fitting inside the frame, so they render as they were reviewed.
    #[serde(default)]
    framing: Option<Framing>,
}

/// How footage sits in a frame of another shape, such as 16:9 footage in a 9:16 format. Filling
/// crops around a focus point, given in thousandths of the picture's width and height, and can
/// glide to a second point over the cut to follow a subject that moves.
#[derive(Debug, Clone, Copy, Deserialize, serde::Serialize, PartialEq, Eq)]
pub(crate) struct Framing {
    pub fill: bool,
    pub x: u16,
    pub y: u16,
    #[serde(default)]
    pub to_x: Option<u16>,
    #[serde(default)]
    pub to_y: Option<u16>,
}

impl Framing {
    /// The framing held still where the cut starts, or where its pan ends.
    fn held(self, at_end: bool) -> Self {
        let (x, y) = if at_end {
            (self.to_x.unwrap_or(self.x), self.to_y.unwrap_or(self.y))
        } else {
            (self.x, self.y)
        };
        Self {
            x,
            y,
            to_x: None,
            to_y: None,
            ..self
        }
    }

    /// Fills the frame around the centre: what a new cut gets when nobody chose.
    pub(crate) const CENTRED: Self = Self {
        fill: true,
        x: 500,
        y: 500,
        to_x: None,
        to_y: None,
    };

    /// The scaling and cropping that put a clip of `seconds` into a `width` by `height` frame.
    fn filter(self, width: u32, height: u32, seconds: f64) -> String {
        if !self.fill {
            return fit_filter(width, height);
        }
        // Eases from the focus to the pan target over the cut, so the crop never jumps.
        let axis = |from: u16, to: Option<u16>, size: &str, out: &str| {
            let from = f64::from(from.min(1000)) / 1000.0;
            let centre = match to.map(|to| f64::from(to.min(1000)) / 1000.0) {
                Some(to) if (to - from).abs() > 0.001 && seconds > 0.1 => {
                    let progress = format!("min(1\\,max(0\\,t/{seconds:.3}))");
                    format!(
                        "({from:.4}+({:.4})*{progress}*{progress}*(3-2*{progress}))",
                        to - from
                    )
                }
                _ => format!("{from:.4}"),
            };
            format!("max(0\\,min({size}-{out}\\,{centre}*{size}-{out}/2))")
        };
        format!(
            "scale={width}:{height}:force_original_aspect_ratio=increase,crop={width}:{height}:{}:{},setsar=1,fps=30:start_time=0",
            axis(self.x, self.to_x, "iw", "ow"),
            axis(self.y, self.to_y, "ih", "oh"),
        )
    }
}

fn fit_filter(width: u32, height: u32) -> String {
    format!(
        "scale={width}:{height}:force_original_aspect_ratio=decrease,pad={width}:{height}:(ow-iw)/2:(oh-ih)/2,setsar=1,fps=30:start_time=0"
    )
}

/// A light colour correction for one cut, applied while its clip is extracted so it costs no
/// extra encode. Neutral values leave the picture unchanged.
#[derive(Debug, Clone, Copy, Deserialize, serde::Serialize, PartialEq, Eq)]
pub(crate) struct Grade {
    /// Hundredths of the full range, -15 to 15.
    pub brightness: i16,
    /// Percent, 80 to 130.
    pub contrast: i16,
    /// Percent, 60 to 140.
    pub saturation: i16,
    /// -10 (cooler) to 10 (warmer).
    pub warmth: i16,
}

impl Grade {
    pub(crate) const NEUTRAL: Self = Self {
        brightness: 0,
        contrast: 100,
        saturation: 100,
        warmth: 0,
    };

    /// The grade within its ranges, or `None` when it would change nothing.
    pub(crate) fn clamped(self) -> Option<Self> {
        let grade = Self {
            brightness: self.brightness.clamp(-15, 15),
            contrast: self.contrast.clamp(80, 130),
            saturation: self.saturation.clamp(60, 140),
            warmth: self.warmth.clamp(-10, 10),
        };
        (grade != Self::NEUTRAL).then_some(grade)
    }

    fn filter(self) -> String {
        let warmth = f64::from(self.warmth) * 0.006;
        format!(
            "eq=brightness={:.2}:contrast={:.2}:saturation={:.2},colorbalance=rm={warmth:.3}:bm={:.3}:rh={:.3}:bh={:.3},",
            f64::from(self.brightness) / 100.0,
            f64::from(self.contrast) / 100.0,
            f64::from(self.saturation) / 100.0,
            -warmth,
            warmth / 2.0,
            -warmth / 2.0,
        )
    }
}

pub(crate) fn preview_cuts(
    result: &Value,
    source_ids: &[i64],
) -> io::Result<Option<Vec<PreviewCut>>> {
    let Some(value) = result.get("cuts") else {
        return Ok(None);
    };
    let cuts: Vec<PreviewCut> = serde_json::from_value(value.clone())?;
    if cuts.is_empty()
        || cuts
            .iter()
            .any(|cut| cut.end_ms <= cut.start_ms || !source_ids.contains(&cut.asset_id))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Preview cuts require increasing times and assets from the frozen source list",
        ));
    }
    Ok(Some(cuts))
}

pub(crate) fn validate_preview_edit(
    result: &Value,
    source_ids: &[i64],
    format_ids: &[i64],
) -> io::Result<()> {
    preview_cuts(result, source_ids)?;
    if let Some(overrides) = result.get("format_cuts") {
        let overrides = overrides.as_object().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "Format cuts must be an object keyed by frozen format ID",
            )
        })?;
        for (key, value) in overrides {
            if !format_ids.iter().any(|id| id.to_string() == *key) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Preview cut format is not in the frozen run",
                ));
            }
            if !value.is_null() {
                preview_cuts(&json!({ "cuts": value }), source_ids)?;
            }
        }
    }
    Ok(())
}

fn cuts_for_format(
    edit: &Value,
    format_id: i64,
    source_ids: &[i64],
) -> io::Result<Option<Vec<PreviewCut>>> {
    match edit
        .get("format_cuts")
        .and_then(|cuts| cuts.get(format_id.to_string()))
    {
        Some(Value::Null) => Ok(None),
        Some(value) => preview_cuts(&json!({ "cuts": value }), source_ids),
        None => preview_cuts(edit, source_ids),
    }
}

/// A full-frame animation played before a cut; `before_cut` equal to the number of cuts plays
/// it at the end.
#[derive(Debug, Clone, Copy, Deserialize, serde::Serialize, PartialEq, Eq)]
pub(crate) struct MotionInsert {
    pub before_cut: usize,
    pub animation: usize,
}

/// An animation drawn over a cut, starting `at_ms` into it.
#[derive(Debug, Clone, Copy, Deserialize, serde::Serialize, PartialEq, Eq)]
pub(crate) struct MotionOverlay {
    pub cut: usize,
    pub animation: usize,
    pub at_ms: u32,
}

/// The approved animations an edit of recorded footage places, and where.
#[derive(Default)]
pub(crate) struct EditMotion {
    /// The placed animations, by their index in the edit's list.
    animations: std::collections::BTreeMap<usize, MotionSpec>,
    inserts: Vec<MotionInsert>,
    overlays: Vec<MotionOverlay>,
}

impl EditMotion {
    fn inserts_before(&self, cut: usize) -> impl Iterator<Item = &MotionSpec> {
        self.inserts
            .iter()
            .filter(move |insert| insert.before_cut == cut)
            .filter_map(|insert| self.animations.get(&insert.animation))
    }

    fn overlays_on(&self, cut: usize) -> impl Iterator<Item = (&MotionSpec, f64)> {
        self.overlays
            .iter()
            .filter(move |overlay| overlay.cut == cut)
            .filter_map(|overlay| {
                self.animations
                    .get(&overlay.animation)
                    .map(|spec| (spec, f64::from(overlay.at_ms) / 1000.0))
            })
    }
}

/// A scene's voiced narration: the managed audio file and the words it says.
type NarrationTrack = (Option<PathBuf>, Option<String>);

fn narration_tracks(
    database: &Path,
    workspace_id: i64,
    run_id: i64,
    edit: &Value,
    scenes: usize,
) -> Result<Vec<NarrationTrack>, Box<dyn Error>> {
    let Some(files) = edit.get("narration_audio").and_then(Value::as_array) else {
        return Ok(vec![(None, None); scenes]);
    };
    (0..scenes)
        .map(|index| {
            let Some(name) = files.get(index).and_then(Value::as_str) else {
                return Ok((None, None));
            };
            if !crate::narration::narration_file_name(name) {
                return Err(
                    io::Error::other("A narration file name is not one Arrumo wrote").into(),
                );
            }
            let path = crate::delivery_verification::managed_delivery_file(
                database,
                workspace_id,
                run_id,
                name,
            )?;
            let words = edit["narration"][index].as_str().map(str::to_owned);
            Ok((Some(path), words))
        })
        .collect()
}

/// Delivered loudness: -14 LUFS integrated with -1.5 dBTP peaks, where social platforms
/// normalize playback.
/// The longer side of a draft the agent checks before it answers.
const DRAFT_MAX_EDGE: u32 = 480;
const MASTER_LOUDNESS: &str = "I=-14:TP=-1.5:LRA=11";
const MASTER_TARGET_LUFS: f64 = -14.0;
/// Audio quieter than this is room tone or near silence; raising it to the target would mostly
/// amplify noise, so it is left as it is.
const QUIETEST_MASTERED_LUFS: f64 = -45.0;

/// The ceiling `loudnorm` keeps peaks under, in dBTP, matching `MASTER_LOUDNESS`.
const MASTER_PEAK_DB: f64 = -1.5;
/// Headroom below the ceiling for the limiter, which works on samples rather than true peaks.
const LIMITER_MARGIN_DB: f64 = 0.3;
/// The quietest ceiling `alimiter` accepts (-24 dB).
const LIMITER_FLOOR: f64 = 0.0625;
/// The loudness range `MASTER_LOUDNESS` targets, and the widest `loudnorm` accepts.
const MASTER_RANGE_LU: f64 = 11.0;
const MAX_RANGE_LU: f64 = 50.0;

/// The numbers a `loudnorm` JSON report gives, or `None` when the audio is silent, nearly
/// silent or could not be measured.
struct Loudness {
    integrated: f64,
    true_peak: f64,
    range: f64,
    threshold: f64,
    offset: f64,
}

impl Loudness {
    fn parse(report: &str) -> Option<Self> {
        let start = report.rfind('{')?;
        let end = start + report[start..].find('}')?;
        let json: Value = serde_json::from_str(&report[start..=end]).ok()?;
        let field = |name: &str| {
            json.get(name)?
                .as_str()?
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|value| value.is_finite())
        };
        Some(Self {
            integrated: field("input_i").filter(|loudness| *loudness > QUIETEST_MASTERED_LUFS)?,
            true_peak: field("input_tp")?,
            range: field("input_lra")?,
            threshold: field("input_thresh")?,
            offset: field("target_offset")?,
        })
    }
}

/// A peak limiter to run before the linear gain when that gain would push peaks past the
/// ceiling. Linear `loudnorm` falls back to a smaller gain in that case and the delivery ends
/// up quieter than the target, typically with a voice over music. Empty when no limiting is needed.
fn peak_limiter(report: &str) -> Option<String> {
    let loudness = Loudness::parse(report)?;
    let gain = MASTER_TARGET_LUFS - loudness.integrated;
    if loudness.true_peak + gain <= MASTER_PEAK_DB {
        return Some(String::new());
    }
    let ceiling = 10f64
        .powf((MASTER_PEAK_DB - gain - LIMITER_MARGIN_DB) / 20.0)
        .clamp(LIMITER_FLOOR, 1.0);
    Some(format!(
        "alimiter=limit={ceiling:.4}:attack=5:release=50:level=disabled,"
    ))
}

/// How many times the limiter is re-sized before mastering goes ahead with what it has.
const LIMITER_ROUNDS: usize = 4;

/// The mastering filter for audio first measured as `report`, re-measuring through `measure`
/// while a limiter is needed. Limiting lowers the integrated loudness, so the gain after it is
/// larger than the gain the ceiling was sized from; each round sizes the ceiling again until
/// the peaks stay under the ceiling at full gain and the gain can be linear.
fn settle_loudness<E>(
    mut report: String,
    mut measure: impl FnMut(&str) -> Result<String, E>,
) -> Result<Option<String>, E> {
    let mut limiter = String::new();
    for _ in 0..LIMITER_ROUNDS {
        match peak_limiter(&report) {
            None => return Ok(None),
            Some(next) if next.is_empty() || next == limiter => break,
            Some(next) => {
                report = measure(&next)?;
                limiter = next;
            }
        }
    }
    Ok(loudness_pass(&report, &limiter))
}

/// The second loudnorm pass from a JSON report measured after `limiter`, or `None` when the
/// audio is silent, nearly silent or could not be measured.
fn loudness_pass(report: &str, limiter: &str) -> Option<String> {
    let loudness = Loudness::parse(report)?;
    // loudnorm stays linear only when the measured range fits the target range; a voice over
    // music with pauses often measures wider than 11 LU, so the range is kept, not compressed.
    // loudnorm can jump its output's timestamps by one of its 100 ms frames, which would put the
    // sound after the jump out of step with the picture, so they are counted again from samples.
    let range = loudness.range.clamp(MASTER_RANGE_LU, MAX_RANGE_LU);
    Some(format!(
        "{limiter}loudnorm=I={MASTER_TARGET_LUFS}:TP={MASTER_PEAK_DB}:LRA={range}:measured_I={}:measured_TP={}:measured_LRA={}:measured_thresh={}:offset={}:linear=true,aresample=48000,asetpts=N/SR/TB",
        loudness.integrated,
        loudness.true_peak,
        loudness.range,
        loudness.threshold,
        loudness.offset,
    ))
}

/// What one stretch of a rendered video is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PartKind {
    /// Cut `n` of an edit of recorded footage.
    Cut(usize),
    /// An animation played full frame before cut `before_cut` (after the last cut when it equals
    /// the number of cuts).
    Insert { before_cut: usize },
    /// Scene `n` of a storyboard.
    Scene(usize),
}

/// One stretch of a rendered video, in seconds on its timeline, as measured from its file.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct RenderedPart {
    pub kind: PartKind,
    pub start: f64,
    pub end: f64,
}

/// Where each cut of a rendered edit of recorded footage comes from.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CutSource {
    pub asset_id: i64,
    /// Seconds into the source where the cut starts.
    pub start: f64,
    /// The library audio the cut plays instead of the clip's own sound, if any.
    pub sound_id: Option<i64>,
    /// Whether the cut is silent, so none of its words are heard.
    pub muted: bool,
}

/// An accepted edit rendered again for a derivative, with what was measured on it.
pub(crate) struct AcceptedRender {
    pub video: PathBuf,
    pub check: RenderCheck,
    /// Each cut's source, by cut number; empty for storyboards.
    pub sources: Vec<CutSource>,
    /// The accepted edit that was rendered.
    pub edit: Value,
}

/// What the host measured on one rendered format, kept with the stage result.
#[derive(Debug, PartialEq)]
pub(crate) struct RenderCheck {
    pub seconds: f64,
    pub expected_seconds: f64,
    /// Where one part ends and the next begins, in seconds on the rendered timeline.
    pub joins: Vec<f64>,
    /// Every part in playing order.
    pub parts: Vec<RenderedPart>,
    /// The joins that pass through a transition: where, which, and for how long.
    pub transitions: Vec<(f64, crate::scene_transitions::Transition, f64)>,
    /// The joins whose sound moves (J and L cuts): where, and by how much; positive carries the
    /// part before over.
    pub sound_shifts: Vec<(f64, f64)>,
}

impl RenderCheck {
    fn to_json(&self) -> Value {
        let round = |value: f64| (value * 1000.0).round() / 1000.0;
        let mut check = json!({
            "seconds": round(self.seconds),
            "expected_seconds": round(self.expected_seconds),
            "joins": self.joins.iter().map(|&at| round(at)).collect::<Vec<_>>(),
            "parts": self.parts.iter().map(|part| {
                let mut entry = match part.kind {
                    PartKind::Cut(cut) => json!({"kind": "cut", "cut": cut}),
                    PartKind::Insert { before_cut } => json!({"kind": "insert", "before_cut": before_cut}),
                    PartKind::Scene(scene) => json!({"kind": "scene", "scene": scene}),
                };
                entry["start"] = json!(round(part.start));
                entry["end"] = json!(round(part.end));
                entry
            }).collect::<Vec<_>>(),
        });
        if !self.transitions.is_empty() {
            check["transitions"] = json!(
                self.transitions
                    .iter()
                    .map(|(at, kind, seconds)| {
                        json!({"at": round(*at), "kind": kind, "seconds": round(*seconds)})
                    })
                    .collect::<Vec<_>>()
            );
        }
        if !self.sound_shifts.is_empty() {
            check["sound_shifts"] = json!(
                self.sound_shifts
                    .iter()
                    .map(|(at, seconds)| json!({"at": round(*at), "seconds": round(*seconds)}))
                    .collect::<Vec<_>>()
            );
        }
        check
    }
}

/// A sound laid over an edit of recorded footage: a voice-over line or a sound effect, starting
/// `at` seconds into cut `cut`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct AudioCue {
    pub cut: usize,
    pub at: f64,
    pub path: PathBuf,
    pub voice: bool,
    /// The source footage and the moment in it (ms) the cue lands on, so a format cut its own
    /// way, such as a portrait version, plays it at the same moment.
    pub source: Option<(i64, u32)>,
}

/// Where a cue plays in a format's clips: the clip's index and seconds into it. A cue anchored
/// to footage plays wherever that moment survives in this format; a cue whose moment was cut
/// from the format is left out.
fn cue_position(cue: &AudioCue, clips: &[RenderClip]) -> Option<(usize, f64)> {
    let Some((asset, moment)) = cue.source else {
        return Some((cue.cut, cue.at));
    };
    let here = |clip: &RenderClip| {
        let (start, end) = clip
            .cut
            .map_or((0, u32::MAX), |cut| (cut.start_ms, cut.end_ms));
        (clip.asset_id == asset && (start..end).contains(&moment))
            .then(|| f64::from(moment - start) / 1000.0)
    };
    // The cut the agent named, when this format keeps it; footage used twice, such as a
    // teaser, would otherwise send the cue to its first use.
    if let Some(at) = clips.get(cue.cut).and_then(here) {
        return Some((cue.cut, at));
    }
    clips
        .iter()
        .enumerate()
        .find_map(|(index, clip)| here(clip).map(|at| (index, at)))
}

/// How a laid sound is levelled: a voice-over line or a sound effect, or a premix of either kind
/// already levelled (see `CUE_BATCH`).
#[derive(Debug, Clone, Copy, PartialEq)]
enum CueSound {
    Voice,
    Effect,
    Voices,
    Effects,
}

impl CueSound {
    fn voice(self) -> bool {
        matches!(self, Self::Voice | Self::Voices)
    }

    /// Voices are levelled like speech; effects sit below speech and play to their end.
    fn level(self) -> &'static str {
        match self {
            Self::Voice => "loudnorm=I=-16:TP=-2:LRA=11,aresample=48000",
            Self::Effect => "volume=-8dB",
            Self::Voices | Self::Effects => "anull",
        }
    }
}

/// The most sounds one FFmpeg run opens to lay them: each input holds its own decoder and queue.
/// More are premixed in batches into one voice track and one effects track the video's length,
/// which mixes to the same sound because mixing only adds.
const CUE_BATCH: usize = 20;

/// Each cue levelled and delayed to its start, from input `index + 1`, labelled `[c{index}]`.
fn cue_chains(cues: &[(f64, CueSound)], graph: &mut String) {
    let stereo = "aformat=sample_rates=48000:channel_layouts=stereo";
    for (index, &(at, sound)) in cues.iter().enumerate() {
        let delay = (at.max(0.0) * 1000.0).round() as u64;
        graph.push_str(&format!(
            "[{input}:a:0]{stereo},{level},{stereo},adelay=delays={delay}:all=1[c{index}];",
            input = index + 1,
            level = sound.level(),
        ));
    }
}

/// The graph that sums cues (inputs `1..`) over input 0, a silent bed the video's length, into
/// `[audio]` the bed's length.
fn premix_graph(cues: &[(f64, CueSound)]) -> String {
    let mut graph = String::new();
    cue_chains(cues, &mut graph);
    let labels: String = (0..cues.len()).map(|index| format!("[c{index}]")).collect();
    graph.push_str(&format!(
        "[0:a:0]{labels}amix=inputs={}:normalize=0:duration=first[audio]",
        cues.len() + 1
    ));
    graph
}

/// The `filter_complex` that lays cues for inputs `1..` over input 0's audio into `[audio]`.
/// The footage's own sound gives way under voices.
fn cue_mix(cues: &[(f64, CueSound)]) -> String {
    let stereo = "aformat=sample_rates=48000:channel_layouts=stereo";
    let mut graph = format!("[0:a:0]{stereo}[base];");
    cue_chains(cues, &mut graph);
    let (mut voices, mut effects) = (Vec::new(), Vec::new());
    for (index, (_, sound)) in cues.iter().enumerate() {
        if sound.voice() {
            voices.push(format!("c{index}"));
        } else {
            effects.push(format!("c{index}"));
        }
    }
    let mut parts = Vec::new();
    if voices.is_empty() {
        parts.push("[base]".to_owned());
    } else {
        let joined: String = voices.iter().map(|label| format!("[{label}]")).collect();
        graph.push_str(&format!(
            // Padded with silence: the compressor stops when its key ends, which would cut the
            // footage's sound short after the last line.
            "{joined}amix=inputs={}:normalize=0:duration=longest,apad,asplit=2[voice][key];\
             [base][key]sidechaincompress=threshold=0.02:ratio=8:attack=20:release=400[ducked];",
            voices.len()
        ));
        parts.extend(["[ducked]".to_owned(), "[voice]".to_owned()]);
    }
    parts.extend(effects.iter().map(|label| format!("[{label}]")));
    graph.push_str(&format!(
        "{}amix=inputs={}:normalize=0:duration=first[audio]",
        parts.concat(),
        parts.len()
    ));
    graph
}

/// The music a storyboard lays under its scenes: a first track, the tracks it changes to at
/// scenes, and whether the music is featured rather than kept in the background.
struct SceneMusic<'a> {
    first: Option<&'a Path>,
    changes: &'a [(PathBuf, usize)],
    featured: bool,
}

/// Removes silence from both ends of a track, keeping 50 ms before and after the sound.
const TRIM_SILENCE: &str = "silenceremove=start_periods=1:start_threshold=-50dB:start_silence=0.05,areverse,\
     silenceremove=start_periods=1:start_threshold=-50dB:start_silence=0.05,areverse";

/// Writes `track` as it plays under a video, without the silence at either end, to `output`.
pub(crate) fn trim_music(track: &Path, output: &Path) -> io::Result<()> {
    let status = crate::quiet_command(crate::media_tools::ffmpeg())
        .args([
            "-nostdin",
            "-v",
            "error",
            "-protocol_whitelist",
            "file",
            "-i",
        ])
        .arg(track)
        .args([
            "-map",
            "0:a:0",
            "-af",
            TRIM_SILENCE,
            "-c:a",
            "pcm_s16le",
            "-y",
        ])
        .arg(output)
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other("The music could not be read"))
    }
}

/// Seconds two music tracks overlap where the music changes.
const MUSIC_CROSSFADE: f64 = 2.0;

/// The filters that make the `[bed]` music stream for a `length`-second video from inputs
/// `1..=starts.len()`, each looped, levelled, and starting at its start time with a crossfade.
fn music_bed(starts: Vec<f64>, length: f64, stereo: &str, featured: bool) -> String {
    let level = if featured {
        "loudnorm=I=-19:TP=-3:LRA=9"
    } else {
        "loudnorm=I=-30:TP=-9:LRA=7"
    };
    if starts.len() <= 1 {
        return format!("[1:a:0]{stereo},{level}[bed];");
    }
    // Each track plays from its own start until the next one has faded in.
    let mut ends: Vec<f64> = starts[1..].to_vec();
    ends.push(length + 1.0);
    let shortest = starts
        .iter()
        .zip(&ends)
        .map(|(start, end)| end - start)
        .fold(f64::INFINITY, f64::min);
    let fade = MUSIC_CROSSFADE.min(shortest / 2.0).max(0.1);
    let mut graph = String::new();
    let last = starts.len() - 1;
    for (index, (start, end)) in starts.iter().zip(&ends).enumerate() {
        let before = if index == 0 { 0.0 } else { fade / 2.0 };
        let after = if index == last { 0.0 } else { fade / 2.0 };
        let seconds = end - start + before + after;
        graph.push_str(&format!(
            "[{input}:a:0]{stereo},atrim=duration={seconds:.3},asetpts=PTS-STARTPTS,{level}[m{index}];",
            input = index + 1
        ));
    }
    let mut current = "m0".to_owned();
    for index in 1..starts.len() {
        let label = if index == last {
            "bed".to_owned()
        } else {
            format!("x{index}")
        };
        graph.push_str(&format!(
            "[{current}][m{index}]acrossfade=d={fade:.3}:c1=qsin:c2=qsin[{label}];"
        ));
        current = label;
    }
    graph
}

/// Every concatenated part may gain or lose an audio frame, so allow a little per part.
fn duration_matches(seconds: f64, parts: &[f64]) -> bool {
    let expected: f64 = parts.iter().sum();
    (seconds - expected).abs() <= 0.1 + 0.05 * parts.len() as f64
}

/// Fades the first and last 30 ms of a cut's audio so joined cuts don't click.
fn cut_audio_filter(length_ms: u32) -> String {
    let fade = (length_ms / 4).min(30);
    if fade == 0 {
        return "apad".to_owned();
    }
    let out = f64::from(length_ms - fade) / 1000.0;
    let fade = f64::from(fade) / 1000.0;
    format!("afade=t=in:st=0:d={fade},afade=t=out:st={out}:d={fade},apad")
}

struct RenderClip {
    asset_id: i64,
    path: PathBuf,
    /// The cut as rendered: its end is the picture's when the edit's ran up to a frame past it.
    cut: Option<PreviewCut>,
    /// The cut as the edit has it, which matches the edit's own per-cut settings.
    planned: Option<PreviewCut>,
    has_audio: bool,
    /// The source picture's size as it plays, turned as the file asks.
    size: (u32, u32),
    /// Sound played instead of the clip's own, in sync from the clip's start, such as its voice
    /// cleaned by a provider.
    audio: Option<PathBuf>,
}

/// What an edit places on its timeline beyond its parts: sounds (see `soundtrack`) and
/// transitions (see `part_transitions`), with each main cut's footage and range, to find a cut in
/// a format that cuts the video its own way.
/// What a render needs from a source: whether it has sound, its picture's size as it plays, and
/// where its cut ends (`u32::MAX` without a cut).
struct SourceInfo {
    has_audio: bool,
    size: (u32, u32),
    end_ms: u32,
}

/// Where a cut ends in a source whose picture lasts `duration` seconds at `rate` ("30000/1001").
/// An end up to one frame past the picture, as rounding leaves it, ends with the picture; one
/// further out, or a cut that starts after it, is `None`.
fn cut_end_within(cut: &PreviewCut, duration: f64, rate: Option<&str>) -> Option<u32> {
    let frame_ms = rate
        .and_then(|rate| rate.split_once('/'))
        .and_then(|(frames, seconds)| {
            Some(frames.parse::<f64>().ok()? / seconds.parse::<f64>().ok()?)
        })
        .filter(|rate| rate.is_finite() && *rate >= 1.0)
        .map_or(1000.0 / 24.0, |rate| (1000.0 / rate).min(1000.0 / 24.0));
    let picture_ms = (duration * 1000.0).round();
    let end = f64::from(cut.end_ms);
    if end <= picture_ms {
        return Some(cut.end_ms);
    }
    let picture_ms = picture_ms as u32;
    (end <= picture_ms as f64 + frame_ms.ceil() && picture_ms > cut.start_ms).then_some(picture_ms)
}

#[derive(Default)]
struct EditTimeline {
    placed: Vec<(crate::soundtrack::PlacedSound, PathBuf)>,
    joins: crate::part_transitions::Joins,
    cuts: Vec<(i64, u32, u32)>,
    /// J and L cuts (see `sound_joins`).
    shifts: Vec<crate::sound_joins::SoundShift>,
    /// Each main cut's own level.
    levels: Vec<crate::sound_joins::CutLevel>,
    /// Each main cut's picture effects.
    effects: Vec<crate::picture_effects::Effects>,
    /// Each main cut's timing (see `cut_timing`).
    timings: Vec<crate::cut_timing::Timing>,
    /// What each main cut shows over it (see `cut_layers`).
    layers: Vec<Vec<crate::cut_layers::Layer>>,
    /// What the whole video shows (see `video_overlays`).
    overlays: crate::video_overlays::VideoOverlays,
    /// Each main cut's custom effect (see `custom_filter`).
    customs: Vec<Option<crate::custom_filter::Custom>>,
    /// Whether the footage's room sound plays under inserted animations (see `room_tone`).
    room_tone: bool,
}

/// The library audio each footage clip plays instead of its own sound, by the clip's asset ID.
pub(crate) fn footage_audio(edit: &Value) -> std::collections::BTreeMap<i64, i64> {
    edit["footage_audio"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(clip, audio)| Some((clip.parse().ok()?, audio.as_i64()?)))
        .collect()
}

const LOST_LEASE: &str = "The render stopped because its run was stopped or taken over";

struct ActiveRender<'a> {
    store: &'a WorkspaceStore,
    workspace_id: i64,
    run_id: i64,
    attempt: i64,
}

impl WorkspaceStore {
    pub fn review_preview_file(
        &self,
        database: &Path,
        workspace_id: i64,
        run_id: i64,
        result_id: i64,
        format_id: i64,
    ) -> Result<PathBuf, Box<dyn Error>> {
        let result: String = self.0.query_row(
            "SELECT result.result_json FROM generation_runs AS run
             JOIN production_results AS result ON result.run_id = run.id AND result.id = run.pending_review_id
             WHERE run.workspace_id = ?1 AND run.id = ?2 AND result.id = ?3
               AND run.state = 'paused' AND result.decision IS NULL AND result.stage_index = run.stage_index
               AND json_extract(run.plan_json, '$.steps[' || run.stage_index || '].stage') = 'preview'",
            params![workspace_id, run_id, result_id],
            |row| row.get(0),
        )?;
        let result: Value = serde_json::from_str(&result)?;
        let mut files = crate::preview_review::preview_files(&result)?;
        let filename = files
            .remove(&format_id)
            .ok_or_else(|| io::Error::other("Preview file is not in the pending review"))?;
        Ok(crate::delivery_verification::managed_delivery_file(
            database,
            workspace_id,
            run_id,
            &filename,
        )?)
    }

    pub fn render_primary_videos(
        &self,
        database: &Path,
        workspace_id: i64,
        run_id: i64,
        attempt: i64,
    ) -> Result<i64, Box<dyn Error>> {
        self.render_clips(
            database,
            ActiveRender {
                store: self,
                workspace_id,
                run_id,
                attempt,
            },
            ProductionStage::FinalRender,
            None,
        )
    }

    pub fn render_preview_videos(
        &self,
        database: &Path,
        workspace_id: i64,
        run_id: i64,
        attempt: i64,
        edit: &Value,
    ) -> Result<i64, Box<dyn Error>> {
        if !edit.is_object() {
            return Err(io::Error::other("Preview edit must be an object").into());
        }
        self.render_clips(
            database,
            ActiveRender {
                store: self,
                workspace_id,
                run_id,
                attempt,
            },
            ProductionStage::Preview,
            Some(edit),
        )
    }

    fn render_clips(
        &self,
        database: &Path,
        renderer: ActiveRender<'_>,
        stage: ProductionStage,
        edit: Option<&Value>,
    ) -> Result<i64, Box<dyn Error>> {
        let ActiveRender {
            workspace_id,
            run_id,
            attempt,
            ..
        } = renderer;
        let (snapshot, plan, index): (String, GenerationPlan, i64) = self.0.query_row(
            "SELECT snapshot_json, plan_json, stage_index FROM generation_runs
             WHERE workspace_id = ?1 AND id = ?2 AND attempt = ?3
             AND state = 'running' AND plan_json IS NOT NULL",
            params![workspace_id, run_id, attempt],
            |row| Ok((row.get(0)?, read_settings(row.get(1)?, 1)?, row.get(2)?)),
        )?;
        if plan.steps.get(index as usize).map(|step| step.stage) != Some(stage) {
            return Err(io::Error::other("The run is not at the requested render stage").into());
        }
        let inputs: RenderInputs = serde_json::from_str(&snapshot)?;
        let edit = match edit {
            Some(edit) => edit.clone(),
            None => self.accepted_preview(run_id, &plan)?,
        };
        let scenes = self.storyboard_scenes(workspace_id, &edit)?;
        let narration = match &scenes {
            Some(scenes) => narration_tracks(database, workspace_id, run_id, &edit, scenes.len())
                .step("Finding the narration audio")?,
            None => Vec::new(),
        };
        if (inputs.draft.source_ids.is_empty() && scenes.is_none()) || inputs.formats.is_empty() {
            return Err(io::Error::other(
                "Rendering requires managed source videos or a storyboard, and output formats",
            )
            .into());
        }
        let format_ids = inputs
            .formats
            .iter()
            .map(|entry| entry.format.id)
            .collect::<Vec<_>>();
        if scenes.is_none() {
            validate_preview_edit(&edit, &inputs.draft.source_ids, &format_ids)?;
        }
        let motion = self
            .edit_motion(workspace_id, &edit)
            .step("Reading the animations")?;
        let cues = self
            .edit_cues(database, workspace_id, run_id, &edit)
            .step("Finding the sound effects")?;
        let music = self
            .edit_music(&asset_root(database), workspace_id, &edit)
            .step("Finding the music")?;
        let music_changes = self
            .edit_music_changes(&asset_root(database), workspace_id, &edit)
            .step("Finding the music changes")?;
        let sounds = self
            .edit_timeline(&asset_root(database), workspace_id, &edit)
            .step("Finding the placed sounds")?;

        let revision = if stage == ProductionStage::Preview {
            crate::preview_review::preview_revision(&self.0, run_id, index)?
        } else {
            None
        };

        if let Some(revision) = &revision {
            for filename in revision.approved.values() {
                crate::delivery_verification::managed_delivery_file(
                    database,
                    workspace_id,
                    run_id,
                    filename,
                )?;
            }
        }

        let preview_max_edge = inputs.preview_settings.map_or(
            crate::preview_settings::LEGACY_PREVIEW_MAX_EDGE,
            |settings| settings.effective_max_edge,
        );
        let (delivery, scratch) = {
            // Serialize directory creation with deletion and recheck the lease before touching disk.
            let tx = Transaction::new_unchecked(&self.0, TransactionBehavior::Immediate)?;
            tx.query_row(
                "SELECT 1 FROM generation_runs WHERE workspace_id = ?1 AND id = ?2 AND attempt = ?3
                 AND state = 'running'",
                params![workspace_id, run_id, attempt],
                |_| Ok(()),
            )?;
            let delivery = delivery_directory(database, workspace_id, run_id);
            fs::create_dir_all(&delivery).step("Creating the delivery folder")?;
            // Plain Windows paths: FFmpeg can't find concat entries next to a `\\?\` path.
            let delivery = dunce::canonicalize(&delivery).step("Resolving the delivery folder")?;
            let scratch = delivery.join(format!("render-attempt-{attempt}"));
            fs::create_dir(&scratch).step("Creating the render folder")?;
            tx.commit()?;
            (delivery, scratch)
        };
        let rendered = (|| -> Result<i64, Box<dyn Error>> {
            let root = asset_root(database);
            let mut clip_sets = Vec::new();
            let mut filenames = Vec::new();
            let mut checks = serde_json::Map::new();
            for output in inputs.formats {
                let mut format = output.format;
                if revision
                    .as_ref()
                    .is_some_and(|revision| !revision.unresolved.contains_key(&format.id))
                {
                    continue;
                }
                if stage == ProductionStage::Preview {
                    format.scale_preview(preview_max_edge);
                }
                if let Some(scenes) = &scenes {
                    let check = renderer
                        .render_scenes(
                            &root,
                            &scratch,
                            scenes,
                            &narration,
                            &format,
                            SceneMusic {
                                first: music.as_deref(),
                                changes: &music_changes,
                                featured: edit["music_level"] == "featured",
                            },
                            &sounds,
                        )
                        .step("Rendering the storyboard scenes")?;
                    checks.insert(format.id.to_string(), check.to_json());
                    if stage == ProductionStage::FinalRender {
                        // Storyboards have no speech to transcribe; caption their on-screen text.
                        fs::write(
                            scratch.join(format!("{}.srt", format.id)),
                            crate::motion_spec::storyboard_subtitles(
                                scenes,
                                &narration
                                    .iter()
                                    .map(|(_, words)| words.as_deref())
                                    .collect::<Vec<_>>(),
                            ),
                        )?;
                    }
                    let filename = if stage == ProductionStage::Preview {
                        format!("preview-{attempt}-{}.mp4", format.id)
                    } else {
                        format!("{}.mp4", format.id)
                    };
                    filenames.push((format.id, filename));
                    continue;
                }
                let cuts = cuts_for_format(&edit, format.id, &inputs.draft.source_ids)?;
                let clips_index =
                    if let Some(index) = clip_sets.iter().position(|(cached, _)| cached == &cuts) {
                        index
                    } else {
                        let clips = renderer
                            .inspect_clips(
                                &root,
                                &inputs.draft.source_ids,
                                cuts.as_deref(),
                                &footage_audio(&edit),
                            )
                            .step("Inspecting the source clips")?;
                        clip_sets.push((cuts, clips));
                        clip_sets.len() - 1
                    };
                let check = renderer
                    .render_format(
                        &root,
                        &scratch,
                        &clip_sets[clips_index].1,
                        &format,
                        &motion,
                        music.as_deref(),
                        &cues,
                        &sounds,
                        None,
                    )
                    .step("Rendering the cut")?;
                checks.insert(format.id.to_string(), check.to_json());
                let filename = if stage == ProductionStage::Preview {
                    format!("preview-{attempt}-{}.mp4", format.id)
                } else {
                    format!("{}.mp4", format.id)
                };
                filenames.push((format.id, filename));
            }
            let mut result = if stage == ProductionStage::Preview {
                let mut result = edit;
                result["preview_videos"] =
                    json!(filenames.iter().map(|(_, name)| name).collect::<Vec<_>>());
                result
            } else {
                json!({ "primary_videos": filenames.iter().map(|(_, name)| name).collect::<Vec<_>>() })
            };
            if checks.is_empty() {
                if let Some(result) = result.as_object_mut() {
                    result.remove("render_checks");
                }
            } else {
                result["render_checks"] = Value::Object(checks);
            }
            self.submit_production_result_with(
                workspace_id,
                run_id,
                attempt,
                stage,
                &result,
                || {
                    for (id, filename) in &filenames {
                        fs::rename(scratch.join(format!("{id}.mp4")), delivery.join(filename))
                            .map_err(|error| {
                                rusqlite::Error::ToSqlConversionFailure(Box::new(error))
                            })?;
                        let captions = scratch.join(format!("{id}.srt"));
                        let destination = delivery.join(format!("{id}.srt"));
                        if captions.is_file() && destination.symlink_metadata().is_err() {
                            fs::rename(captions, destination).map_err(|error| {
                                rusqlite::Error::ToSqlConversionFailure(Box::new(error))
                            })?;
                        }
                    }
                    Ok(())
                },
            )
            .map_err(Into::into)
        })();
        if let Err(error) = fs::remove_dir_all(&scratch)
            && error.kind() != io::ErrorKind::NotFound
        {
            eprintln!("Temporary render files could not be cleaned up: {error}");
        }
        rendered
    }
    /// Renders the run's accepted preview edit at any size into `<directory>/0.mp4`, for
    /// derivatives such as portrait cuts. Cuts without their own framing use `default_framing`.
    /// The caller holds the run's current lease.
    pub(crate) fn render_accepted_edit(
        &self,
        database: &Path,
        (workspace_id, run_id, attempt): (i64, i64, i64),
        (width, height): (u32, u32),
        directory: &Path,
        default_framing: Option<Framing>,
    ) -> Result<AcceptedRender, Box<dyn Error>> {
        let (snapshot, plan): (String, GenerationPlan) = self.0.query_row(
            "SELECT snapshot_json, plan_json FROM generation_runs
             WHERE workspace_id = ?1 AND id = ?2 AND attempt = ?3
             AND state = 'running' AND plan_json IS NOT NULL",
            params![workspace_id, run_id, attempt],
            |row| Ok((row.get(0)?, read_settings(row.get(1)?, 1)?)),
        )?;
        let inputs: RenderInputs = serde_json::from_str(&snapshot)?;
        let edit = self.accepted_preview(run_id, &plan)?;
        let format = Dimensions {
            id: 0,
            width,
            height,
        };
        self.render_edit(
            database,
            (workspace_id, run_id, attempt),
            (&inputs, edit, format),
            directory,
            (default_framing, false),
        )
    }

    /// Renders `edit`, a candidate cut of the running run, whole and small into
    /// `<directory>/0.mp4` for the agent to check before it answers. Nothing is kept: no result,
    /// delivery file or saved order. Returns the video and its length in seconds.
    pub(crate) fn render_draft_edit(
        &self,
        database: &Path,
        (workspace_id, run_id, attempt): (i64, i64, i64),
        edit: &Value,
        directory: &Path,
    ) -> Result<(PathBuf, f64), Box<dyn Error>> {
        let snapshot: String = self.0.query_row(
            "SELECT snapshot_json FROM generation_runs
             WHERE workspace_id = ?1 AND id = ?2 AND attempt = ?3
             AND state = 'running'",
            params![workspace_id, run_id, attempt],
            |row| row.get(0),
        )?;
        let inputs: RenderInputs = serde_json::from_str(&snapshot)?;
        let mut format = inputs
            .formats
            .first()
            .map(|output| output.format.clone())
            .ok_or_else(|| io::Error::other("The run has no output format"))?;
        format.scale_preview(DRAFT_MAX_EDGE);
        validate_preview_edit(edit, &inputs.draft.source_ids, &[format.id])?;
        format.id = 0;
        let rendered = self.render_edit(
            database,
            (workspace_id, run_id, attempt),
            (&inputs, edit.clone(), format),
            directory,
            (None, true),
        )?;
        let seconds = probe_duration(&rendered.video)?;
        Ok((rendered.video, seconds))
    }

    /// Renders `edit` at `format`'s size into `<directory>/0.mp4`. A `whole` video keeps its
    /// joins, timings and overlays; otherwise it is cut into pieces later and must not.
    fn render_edit(
        &self,
        database: &Path,
        (workspace_id, run_id, attempt): (i64, i64, i64),
        (inputs, edit, format): (&RenderInputs, Value, Dimensions),
        directory: &Path,
        (default_framing, whole): (Option<Framing>, bool),
    ) -> Result<AcceptedRender, Box<dyn Error>> {
        let renderer = ActiveRender {
            store: self,
            workspace_id,
            run_id,
            attempt,
        };
        let root = asset_root(database);
        if let Some(scenes) = self.storyboard_scenes(workspace_id, &edit)? {
            let narration = narration_tracks(database, workspace_id, run_id, &edit, scenes.len())?;
            let music = self.edit_music(&root, workspace_id, &edit)?;
            let changes = self.edit_music_changes(&root, workspace_id, &edit)?;
            let check = renderer.render_scenes(
                &root,
                directory,
                &scenes,
                &narration,
                &format,
                SceneMusic {
                    first: music.as_deref(),
                    changes: &changes,
                    featured: edit["music_level"] == "featured",
                },
                &self.edit_timeline(&root, workspace_id, &edit)?,
            )?;
            Ok(AcceptedRender {
                video: directory.join("0.mp4"),
                check,
                sources: Vec::new(),
                edit,
            })
        } else {
            let source_ids = &inputs.draft.source_ids;
            let cuts = preview_cuts(&edit, source_ids)?;
            let clips = renderer.inspect_clips(
                &root,
                source_ids,
                cuts.as_deref(),
                &footage_audio(&edit),
            )?;
            let motion = self.edit_motion(workspace_id, &edit)?;
            let music = self.edit_music(&root, workspace_id, &edit)?;
            let cues = self.edit_cues(database, workspace_id, run_id, &edit)?;
            // Pieces of this video become portrait cuts, which must never open mid-transition
            // nor carry another cut's sound, nor the whole video's logo or progress bar.
            let timeline = self.edit_timeline(&root, workspace_id, &edit)?;
            let sounds = if whole {
                timeline
            } else {
                EditTimeline {
                    joins: Default::default(),
                    shifts: Vec::new(),
                    timings: Vec::new(),
                    overlays: Default::default(),
                    ..timeline
                }
            };
            let check = renderer.render_format(
                &root,
                directory,
                &clips,
                &format,
                &motion,
                music.as_deref(),
                &cues,
                &sounds,
                default_framing,
            )?;
            let levels = crate::sound_joins::read_levels(&edit);
            let sources = clips
                .iter()
                .enumerate()
                .map(|(index, clip)| CutSource {
                    asset_id: clip.asset_id,
                    start: clip
                        .cut
                        .as_ref()
                        .map_or(0.0, |cut| f64::from(cut.start_ms) / 1000.0),
                    sound_id: footage_audio(&edit).get(&clip.asset_id).copied(),
                    muted: levels.get(index).is_some_and(|level| level.muted),
                })
                .collect();
            Ok(AcceptedRender {
                video: directory.join("0.mp4"),
                check,
                sources,
                edit,
            })
        }
    }

    /// The animations an edit of recorded footage places, validated against the workspace.
    fn edit_motion(&self, workspace_id: i64, edit: &Value) -> Result<EditMotion, Box<dyn Error>> {
        let Some(animations) = edit.get("animations").and_then(Value::as_array) else {
            return Ok(EditMotion::default());
        };
        let images: Vec<i64> = self
            .workspace_images(workspace_id)?
            .into_iter()
            .map(|image| image.id)
            .collect();
        // Animations may show the workspace's clips and play its sounds, like storyboard scenes.
        let media = |kind: &str| -> rusqlite::Result<Vec<i64>> {
            self.0
                .prepare(
                    "SELECT id FROM workspace_assets
                     WHERE workspace_id = ?1 AND kind = ?2 AND superseded = 0",
                )?
                .query_map(params![workspace_id, kind], |row| row.get(0))?
                .collect()
        };
        let (clips, sounds) = (media("video")?, media("audio")?);
        let list = |key: &str| edit.get(key).cloned().unwrap_or(Value::Array(Vec::new()));
        let inserts: Vec<MotionInsert> = serde_json::from_value(list("motion_inserts"))?;
        let overlays: Vec<MotionOverlay> = serde_json::from_value(list("motion_overlays"))?;
        let over_joins: Vec<usize> = crate::part_transitions::read(edit)?
            .transitions
            .iter()
            .filter_map(|transition| transition.animation)
            .collect();
        // Only placed animations are read, so the work is bounded by the placements, however
        // many library animations the plan listed.
        let mut placed = std::collections::BTreeMap::new();
        let indexes = inserts.iter().map(|insert| insert.animation);
        for index in indexes
            .chain(overlays.iter().map(|overlay| overlay.animation))
            .chain(over_joins)
        {
            if placed.contains_key(&index) {
                continue;
            }
            let spec = animations.get(index).ok_or_else(|| {
                io::Error::other("The edit places animations it does not include")
            })?;
            let spec = MotionSpec::from_saved_with_media(
                spec,
                |id| images.contains(&id),
                |id| clips.contains(&id),
                |id| sounds.contains(&id),
            )
            .map_err(io::Error::other)?;
            placed.insert(index, spec);
        }
        Ok(EditMotion {
            animations: placed,
            inserts,
            overlays,
        })
    }

    /// The voice-over lines and sound effects an edit of recorded footage lays, validated: sound
    /// effects are audio in this workspace and voice-over files are ones Arrumo wrote for the run.
    fn edit_cues(
        &self,
        database: &Path,
        workspace_id: i64,
        run_id: i64,
        edit: &Value,
    ) -> Result<Vec<AudioCue>, Box<dyn Error>> {
        let root = asset_root(database);
        let at = |entry: &Value| entry["at_ms"].as_u64().unwrap_or(0) as f64 / 1000.0;
        let cut = |entry: &Value| entry["cut"].as_u64().map(|cut| cut as usize);
        // The moment in the source footage a cue lands on, from the main cut it names.
        let source = |entry: &Value| -> Option<(i64, u32)> {
            let main = &edit["cuts"][entry["cut"].as_u64()? as usize];
            let (start, end) = (main["start_ms"].as_u64()?, main["end_ms"].as_u64()?);
            let moment = (start + entry["at_ms"].as_u64().unwrap_or(0)).min(end.saturating_sub(1));
            Some((main["asset_id"].as_i64()?, u32::try_from(moment).ok()?))
        };
        let mut cues = Vec::new();
        for entry in edit["sound_cues"].as_array().into_iter().flatten() {
            let (Some(cut), Some(asset)) = (cut(entry), entry["asset_id"].as_i64()) else {
                return Err(io::Error::other("A sound effect in the edit is incomplete").into());
            };
            let path = self.music_track(&root, workspace_id, &json!({"asset_id": asset}))?;
            cues.push(AudioCue {
                cut,
                at: at(entry),
                path,
                voice: false,
                source: source(entry),
            });
        }
        for entry in edit["voice_cues"].as_array().into_iter().flatten() {
            let (Some(cut), Some(file)) = (cut(entry), entry["file"].as_str()) else {
                continue;
            };
            if !crate::narration::voice_over_file_name(file) {
                return Err(
                    io::Error::other("A voice-over file name is not one Arrumo wrote").into(),
                );
            }
            let path = crate::delivery_verification::managed_delivery_file(
                database,
                workspace_id,
                run_id,
                file,
            )?;
            cues.push(AudioCue {
                cut,
                at: at(entry),
                path,
                voice: true,
                source: source(entry),
            });
        }
        Ok(cues)
    }

    /// The sounds an edit places on its timeline, each with its workspace audio file.
    fn edit_timeline(
        &self,
        root: &Path,
        workspace_id: i64,
        edit: &Value,
    ) -> Result<EditTimeline, Box<dyn Error>> {
        let placed = crate::soundtrack::read(edit)?
            .into_iter()
            .map(|sound| {
                let path =
                    self.music_track(root, workspace_id, &json!({"asset_id": sound.asset_id}))?;
                Ok((sound, path))
            })
            .collect::<Result<Vec<_>, Box<dyn Error>>>()?;
        let cuts = edit["cuts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|cut| {
                Some((
                    cut["asset_id"].as_i64()?,
                    u32::try_from(cut["start_ms"].as_u64()?).ok()?,
                    u32::try_from(cut["end_ms"].as_u64()?).ok()?,
                ))
            })
            .collect();
        Ok(EditTimeline {
            placed,
            joins: crate::part_transitions::read(edit)?,
            cuts,
            shifts: crate::sound_joins::read_shifts(edit)?,
            levels: crate::sound_joins::read_levels(edit),
            effects: crate::picture_effects::read(edit),
            timings: crate::cut_timing::read(edit),
            layers: crate::cut_layers::read(edit),
            overlays: crate::video_overlays::read(edit),
            customs: crate::custom_filter::read(edit),
            room_tone: crate::room_tone::read(edit),
        })
    }

    /// The workspace audio file an edit lays under the video as background music, if any.
    fn edit_music(
        &self,
        root: &Path,
        workspace_id: i64,
        edit: &Value,
    ) -> Result<Option<PathBuf>, Box<dyn Error>> {
        let Some(music) = edit.get("music") else {
            return Ok(None);
        };
        self.music_track(root, workspace_id, music).map(Some)
    }

    /// The workspace audio file a music entry (`{"asset_id": …}`) names.
    fn music_track(
        &self,
        root: &Path,
        workspace_id: i64,
        music: &Value,
    ) -> Result<PathBuf, Box<dyn Error>> {
        let invalid =
            || io::Error::other("The edit's music is not an audio file in this workspace");
        let id = music["asset_id"].as_i64().ok_or_else(invalid)?;
        self.0
            .query_row(
                "SELECT 1 FROM workspace_assets
                 WHERE workspace_id = ?1 AND id = ?2 AND kind = 'audio' AND superseded = 0",
                params![workspace_id, id],
                |_| Ok(()),
            )
            .map_err(crate::caused(invalid()))?;
        Ok(dunce::canonicalize(asset_path(root, workspace_id, id))
            .io_step("Finding an audio track's file")?)
    }

    /// The tracks a storyboard edit changes its music to, each with the scene it starts on.
    fn edit_music_changes(
        &self,
        root: &Path,
        workspace_id: i64,
        edit: &Value,
    ) -> Result<Vec<(PathBuf, usize)>, Box<dyn Error>> {
        let Some(changes) = edit.get("music_changes").and_then(Value::as_array) else {
            return Ok(Vec::new());
        };
        changes
            .iter()
            .map(|change| {
                let scene = change["scene"].as_u64().unwrap_or(0) as usize;
                Ok((self.music_track(root, workspace_id, change)?, scene))
            })
            .collect()
    }

    /// The validated scenes of a storyboard edit, or `None` for an edit of recorded footage.
    fn storyboard_scenes(
        &self,
        workspace_id: i64,
        edit: &Value,
    ) -> Result<Option<Vec<MotionSpec>>, Box<dyn Error>> {
        let Some(scenes) = edit.get("scenes") else {
            return Ok(None);
        };
        let scenes = scenes
            .as_array()
            .filter(|scenes| !scenes.is_empty())
            .ok_or_else(|| io::Error::other("A storyboard needs at least one scene"))?;
        let images: Vec<i64> = self
            .workspace_images(workspace_id)?
            .into_iter()
            .map(|image| image.id)
            .collect();
        let is_clip = |id: i64| {
            self.0
                .query_row(
                    "SELECT 1 FROM workspace_assets
                     WHERE workspace_id = ?1 AND id = ?2 AND kind = 'video' AND superseded = 0",
                    params![workspace_id, id],
                    |_| Ok(()),
                )
                .is_ok()
        };
        let is_sound = |id: i64| {
            self.0
                .query_row(
                    "SELECT 1 FROM workspace_assets
                     WHERE workspace_id = ?1 AND id = ?2 AND kind = 'audio' AND superseded = 0",
                    params![workspace_id, id],
                    |_| Ok(()),
                )
                .is_ok()
        };
        scenes
            .iter()
            .map(|scene| {
                MotionSpec::from_saved_with_media(
                    scene,
                    |id| images.contains(&id),
                    is_clip,
                    is_sound,
                )
                .map_err(|reason| io::Error::other(reason).into())
            })
            .collect::<Result<Vec<_>, Box<dyn Error>>>()
            .map(|mut scenes| {
                crate::motion_spec::continue_clips(&mut scenes);
                Some(scenes)
            })
    }

    pub(crate) fn accepted_preview(
        &self,
        run_id: i64,
        plan: &GenerationPlan,
    ) -> Result<Value, Box<dyn Error>> {
        let (preview_index, preview_step) = plan
            .steps
            .iter()
            .enumerate()
            .find(|(_, step)| step.stage == ProductionStage::Preview)
            .ok_or_else(|| io::Error::other("No preview step exists in the saved plan"))?;
        let preview: String = self.0.query_row(
            "SELECT result_json FROM production_results
             WHERE run_id = ?1 AND stage_index = ?2
               AND ((?3 AND decision = 'approved') OR (NOT ?3 AND decision IS NULL))
             ORDER BY id DESC LIMIT 1",
            params![run_id, preview_index as i64, preview_step.review_required],
            |row| row.get(0),
        )?;
        Ok(serde_json::from_str(&preview)?)
    }
}

impl ActiveRender<'_> {
    /// Renders each scene at the format's size and joins them into `<format id>.mp4`.
    #[allow(clippy::too_many_arguments)]
    fn render_scenes(
        &self,
        root: &Path,
        scratch: &Path,
        scenes: &[MotionSpec],
        narration: &[NarrationTrack],
        format: &Dimensions,
        music: SceneMusic<'_>,
        sounds: &EditTimeline,
    ) -> Result<RenderCheck, Box<dyn Error>> {
        let directory = scratch.join(format!("scenes-{}", format.id));
        fs::create_dir(&directory).io_step("Creating a folder")?;
        let workspace = self.workspace_id;
        let images = |id: i64| dunce::canonicalize(asset_path(root, workspace, id)).ok();
        let fonts = self
            .store
            .run_brand_kit(root, self.workspace_id, self.run_id)?;
        crate::motion_spec::ensure_fonts(&directory, &fonts)?;
        let mut renewed = Instant::now();
        let mut check = || self.keep_lease(&mut renewed);
        let parts = crate::parallel_render::render_parts(
            scenes.len(),
            &|index, check| {
                let name = format!("scene-{index}.mov");
                render_spec_with_audio(
                    &scenes[index],
                    (format.width, format.height),
                    &directory,
                    &name,
                    &images,
                    &fonts,
                    narration.get(index).and_then(|(audio, _)| audio.as_deref()),
                    check,
                )?;
                probe_duration(&directory.join(&name))
            },
            &mut check,
        )?;
        let kinds: Vec<PartKind> = (0..scenes.len()).map(PartKind::Scene).collect();
        let manifest: String = (0..scenes.len())
            .map(|index| format!("file scene-{index}.mov\n"))
            .collect();
        fs::write(directory.join("scenes.ffconcat"), manifest).io_step("Writing a file")?;
        let output = scratch.join(format!("{}-joined.mp4", format.id));
        let transitions: Vec<_> = scenes.iter().map(|scene| scene.transition).collect();
        let args: Vec<String> = if transitions[..transitions.len().saturating_sub(1)]
            .iter()
            .any(|transition| !transition.is_none())
        {
            // Pictures are joined through the transitions; the soundtrack is the plain join.
            let names: Vec<String> = (0..scenes.len())
                .map(|index| format!("scene-{index}.mov"))
                .collect();
            let threads = crate::render_memory::budget().encode_threads.to_string();
            let encode: Vec<String> = [
                "-r", "30", "-c:v", "libx264", "-crf", "17", "-preset", "medium", "-threads",
                &threads, "-pix_fmt", "yuv420p",
            ]
            .map(String::from)
            .to_vec();
            crate::scene_transitions::join_scene_video(
                &directory,
                &names,
                &parts,
                &transitions,
                (format.width, format.height),
                ("scenes-video.mp4", &encode),
                &mut check,
            )?;
            let mut args: Vec<String> = [
                "-nostdin",
                "-v",
                "error",
                "-protocol_whitelist",
                "file",
                "-i",
                "scenes-video.mp4",
                "-f",
                "concat",
                "-safe",
                "1",
                "-i",
                "scenes.ffconcat",
                "-map",
                "0:v:0",
                "-map",
                "1:a:0",
                "-c:v",
                "copy",
                "-c:a",
                "aac",
                "-ar",
                "48000",
                "-ac",
                "2",
                "-movflags",
                "+faststart",
                "-y",
            ]
            .map(String::from)
            .to_vec();
            args.push(output.to_string_lossy().into_owned());
            args
        } else {
            [
                "-nostdin",
                "-v",
                "error",
                "-protocol_whitelist",
                "file",
                "-f",
                "concat",
                "-safe",
                "1",
                "-i",
                "scenes.ffconcat",
                "-c:v",
                "copy",
                "-c:a",
                "aac",
                "-ar",
                "48000",
                "-ac",
                "2",
                "-movflags",
                "+faststart",
                "-y",
            ]
            .map(String::from)
            .into_iter()
            .chain([output.to_string_lossy().into_owned()])
            .collect()
        };
        run_ffmpeg(&directory, &args, &mut check)?;
        let finished = scratch.join(format!("{}.mp4", format.id));
        let staged = scratch.join(format!("{}-staged.mp4", format.id));
        // Each music track starts where its scene starts.
        let starts: Vec<f64> = parts
            .iter()
            .scan(0.0, |elapsed, length| {
                let start = *elapsed;
                *elapsed += length;
                Some(start)
            })
            .collect();
        let tracks: Vec<(&Path, f64)> = music
            .first
            .map(|first| (first, 0.0))
            .into_iter()
            .chain(music.changes.iter().filter_map(|(path, scene)| {
                starts
                    .get(*scene)
                    .filter(|_| *scene > 0)
                    .map(|start| (path.as_path(), *start))
            }))
            .collect();
        let voiced = narration.iter().any(|(audio, _)| audio.is_some());
        self.add_soundtrack(&output, &staged, &finished, &tracks, music.featured, voiced)?;
        self.lay_sounds(&finished, &parts, &kinds, &[], &[], sounds)?;
        self.check_render(&finished, &parts, &kinds)
    }

    /// Masters the joined scenes' audio with their music into `finished`. `master_audio` uses up
    /// its input, so only a file it did not read is removed here.
    fn add_soundtrack(
        &self,
        joined: &Path,
        staged: &Path,
        finished: &Path,
        tracks: &[(&Path, f64)],
        featured: bool,
        voiced: bool,
    ) -> Result<(), Box<dyn Error>> {
        match tracks.is_empty() {
            // With a voice, the music sits under the mastered narration as it does under speech.
            false if voiced => {
                self.master_audio(joined, staged)?;
                self.lay_music_tracks(staged, tracks, featured, finished)?;
                fs::remove_file(staged).io_step("Removing a file")?;
            }
            // Without one, the music is the whole soundtrack, so it is mastered to full level.
            false => {
                self.lay_music_tracks(joined, tracks, featured, staged)?;
                self.master_audio(staged, finished)?;
                fs::remove_file(joined).io_step("Removing a file")?;
            }
            true => self.master_audio(joined, finished)?,
        }
        Ok(())
    }

    fn inspect_clips(
        &self,
        root: &Path,
        source_ids: &[i64],
        cuts: Option<&[PreviewCut]>,
        audio: &std::collections::BTreeMap<i64, i64>,
    ) -> Result<Vec<RenderClip>, Box<dyn Error>> {
        let sources: Vec<_> = match cuts {
            Some(cuts) => cuts.iter().map(|cut| (cut.asset_id, Some(cut))).collect(),
            None => source_ids.iter().map(|&id| (id, None)).collect(),
        };
        sources
            .into_iter()
            .map(|(id, cut)| {
                let path = asset_path(root, self.workspace_id, id);
                if !path
                    .symlink_metadata()
                    .io_step("Checking a file")?
                    .is_file()
                {
                    return Err(io::Error::other("A managed source video is missing").into());
                }
                let path = dunce::canonicalize(&path).io_step("Resolving a path")?;
                let SourceInfo {
                    has_audio,
                    size,
                    end_ms,
                } = self.inspect_source(&path, cut)?;
                let audio = match audio.get(&id) {
                    Some(&audio) => Some(
                        dunce::canonicalize(asset_path(root, self.workspace_id, audio))
                            .map_err(crate::because("A clip's replacement sound is missing"))?,
                    ),
                    None => None,
                };
                Ok(RenderClip {
                    asset_id: id,
                    path,
                    cut: cut.copied().map(|cut| PreviewCut { end_ms, ..cut }),
                    planned: cut.copied(),
                    has_audio,
                    size,
                    audio,
                })
            })
            .collect()
    }

    /// Confirms the run is still this render's, between renewals. The attempt is the fence: a lease
    /// that lapsed while nobody took the run over, as when the computer slept, is renewed at the
    /// next renewal and the render carries on; a stop, a cancel or a newer attempt ends it.
    fn confirm_lease(&self) -> Result<(), Box<dyn Error>> {
        let held = self
            .store
            .0
            .query_row(
                "SELECT id FROM generation_runs WHERE workspace_id = ?1 AND id = ?2 AND attempt = ?3
                 AND state = 'running'",
                params![self.workspace_id, self.run_id, self.attempt],
                |_| Ok(()),
            )
            .optional()?;
        held.ok_or_else(|| self.lost_lease())
    }

    /// Why the lease is gone, from the run as it is now, so a report can tell a stop, a takeover
    /// and a lapse apart.
    fn lost_lease(&self) -> Box<dyn Error> {
        let now: Option<(String, i64, Option<i64>)> = self
            .store
            .0
            .query_row(
                "SELECT state, attempt, unixepoch() - lease_until FROM generation_runs
                 WHERE workspace_id = ?1 AND id = ?2",
                params![self.workspace_id, self.run_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .ok()
            .flatten();
        let detail = match now {
            None => "the run no longer exists".to_owned(),
            Some((state, attempt, lapsed)) => {
                let lease = lapsed.map_or("no lease".to_owned(), |seconds| {
                    if seconds >= 0 {
                        format!("lease lapsed {seconds} s ago")
                    } else {
                        format!("lease held for {} s more", -seconds)
                    }
                });
                format!(
                    "run {state}, attempt {attempt} (this render is attempt {}), {lease}",
                    self.attempt
                )
            }
        };
        io::Error::other(format!("{LOST_LEASE} ({detail})")).into()
    }

    /// Renews the lease every ten seconds and confirms it in between, for any step that runs
    /// longer than the lease, such as rendering an animation.
    fn keep_lease(&self, renewed: &mut Instant) -> Result<(), Box<dyn Error>> {
        if renewed.elapsed() < Duration::from_secs(10) {
            return self.confirm_lease();
        }
        *renewed = Instant::now();
        self.renew_lease()
    }

    /// Renews the lease now, before a step that may follow a long one.
    fn renew_lease(&self) -> Result<(), Box<dyn Error>> {
        self.store
            .renew_generation_lease(self.workspace_id, self.run_id, self.attempt)
            .optional()?
            .map(drop)
            .ok_or_else(|| self.lost_lease())
    }

    fn run(&self, command: &mut Command, operation: &str) -> Result<(), Box<dyn Error>> {
        self.run_output(command, operation).map(drop)
    }

    /// Runs FFmpeg while keeping the lease, returning what it wrote to stderr.
    fn run_output(&self, command: &mut Command, operation: &str) -> Result<String, Box<dyn Error>> {
        self.renew_lease()?;
        let mut heartbeat = Instant::now();
        run_command(command, operation, &mut || self.keep_lease(&mut heartbeat))
    }

    /// Writes `input` to `output` with its audio at the delivery loudness, measured first so
    /// the gain is linear, with peaks limited first when the gain would clip them. A silent or
    /// nearly silent video is moved unchanged.
    fn master_audio(&self, input: &Path, output: &Path) -> Result<(), Box<dyn Error>> {
        let measure = |limiter: &str| {
            self.run_output(
                crate::quiet_command(crate::media_tools::ffmpeg())
                    .args(["-nostdin", "-hide_banner", "-nostats", "-v", "info"])
                    .args(["-protocol_whitelist", "file", "-i"])
                    .arg(input)
                    .args(["-map", "0:a:0", "-af"])
                    .arg(format!(
                        "{limiter}loudnorm={MASTER_LOUDNESS}:print_format=json"
                    ))
                    .args(["-f", "null", "-"]),
                "measuring loudness",
            )
        };
        let filter = settle_loudness(measure("")?, measure)?;
        let Some(filter) = filter else {
            fs::rename(input, output).io_step("Moving a file")?;
            return Ok(());
        };
        self.run(
            crate::quiet_command(crate::media_tools::ffmpeg())
                .args([
                    "-nostdin",
                    "-v",
                    "error",
                    "-protocol_whitelist",
                    "file",
                    "-i",
                ])
                .arg(input)
                .args(["-map", "0:v:0", "-map", "0:a:0", "-c:v", "copy", "-af"])
                .arg(filter)
                .args(["-c:a", "aac", "-ar", "48000", "-ac", "2"])
                .args(["-movflags", "+faststart", "-y"])
                .arg(output),
            "evening out the loudness",
        )?;
        fs::remove_file(input).io_step("Removing a file")?;
        Ok(())
    }

    fn inspect_source(
        &self,
        path: &Path,
        cut: Option<&PreviewCut>,
    ) -> Result<SourceInfo, Box<dyn Error>> {
        self.renew_lease()?;
        let output = crate::quiet_command(crate::media_tools::ffprobe())
            .args([
                "-v",
                "error",
                "-protocol_whitelist",
                "file",
                "-show_entries",
                "stream=codec_type,duration,width,height,avg_frame_rate:stream_side_data=rotation:format=duration",
                "-of",
                "json",
            ])
            .arg(path)
            .launch_output()?;
        if !output.status.success() {
            return Err(io::Error::other("Could not inspect a source video").into());
        }
        let info: Value = serde_json::from_slice(&output.stdout)?;
        let streams = info["streams"]
            .as_array()
            .ok_or_else(|| io::Error::other("No streams found in managed source"))?;
        let video = streams
            .iter()
            .find(|stream| stream["codec_type"] == "video")
            .ok_or_else(|| io::Error::other("Managed source has no video stream"))?;
        let mut end_ms = cut.map_or(u32::MAX, |cut| cut.end_ms);
        if let Some(cut) = cut {
            let duration = [&video["duration"], &info["format"]["duration"]]
                .into_iter()
                .filter_map(Value::as_str)
                .find_map(|duration| {
                    duration
                        .parse::<f64>()
                        .ok()
                        .filter(|value| value.is_finite())
                })
                .ok_or_else(|| io::Error::other("Could not determine duration of a cut source"))?;
            end_ms = cut_end_within(cut, duration, video["avg_frame_rate"].as_str()).ok_or_else(
                || {
                    io::Error::other(format!(
                        "Preview cut ends beyond the duration of source {}",
                        cut.asset_id
                    ))
                },
            )?;
        }
        let side = |key: &str| {
            video[key]
                .as_u64()
                .and_then(|value| u32::try_from(value).ok())
        };
        let turned = video["side_data_list"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|data| data["rotation"].as_f64())
            .any(|degrees| (degrees.abs().round() as i64) % 180 == 90);
        let size = match (side("width"), side("height")) {
            (Some(width), Some(height)) if turned => (height, width),
            (Some(width), Some(height)) => (width, height),
            _ => (1920, 1080),
        };
        Ok(SourceInfo {
            has_audio: streams.iter().any(|stream| stream["codec_type"] == "audio"),
            size,
            end_ms,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn render_format(
        &self,
        root: &Path,
        scratch: &Path,
        clips: &[RenderClip],
        format: &Dimensions,
        motion: &EditMotion,
        music: Option<&Path>,
        cues: &[AudioCue],
        sounds: &EditTimeline,
        default_framing: Option<Framing>,
    ) -> Result<RenderCheck, Box<dyn Error>> {
        let Dimensions { id, width, height } = format;
        let pixel_format = if width % 2 == 0 && height % 2 == 0 {
            "yuv420p"
        } else {
            "yuv444p"
        };
        let workspace = self.workspace_id;
        let images = |asset: i64| dunce::canonicalize(asset_path(root, workspace, asset)).ok();
        let fonts = self
            .store
            .run_brand_kit(root, self.workspace_id, self.run_id)?;
        crate::motion_spec::ensure_fonts(scratch, &fonts)?;
        let mut renewed = Instant::now();
        let mut check = || self.keep_lease(&mut renewed);
        // The parts in playing order: the inserts before each cut, then the cut, and the inserts
        // after the last cut.
        let jobs: Vec<(PartKind, String)> = (0..=clips.len())
            .flat_map(|cut| {
                let inserts = (0..motion.inserts_before(cut).count()).map(move |number| {
                    (
                        PartKind::Insert { before_cut: cut },
                        format!("insert-{id}-{cut}-{number}.mov"),
                    )
                });
                let footage = (cut < clips.len())
                    .then(|| (PartKind::Cut(cut), format!("clip-{id}-{cut}.mov")));
                inserts.chain(footage)
            })
            .collect();
        let footage: Vec<crate::soundtrack::Footage> = clips
            .iter()
            .map(|clip| {
                let (from, to) = clip
                    .planned
                    .map_or((0, u32::MAX), |cut| (cut.start_ms, cut.end_ms));
                (clip.asset_id, from, to)
            })
            .collect();
        let inserts: Vec<usize> = motion
            .inserts
            .iter()
            .map(|insert| insert.before_cut)
            .collect();
        // Transitions are planned on the parts' expected lengths, to know before rendering which
        // parts are joined again; their placement uses the lengths rendered.
        let looks = crate::picture_effects::for_clips(&sounds.cuts, &sounds.effects, &footage);
        let timings = crate::cut_timing::for_clips(&sounds.cuts, &sounds.timings, &footage);
        let layers = crate::cut_layers::for_clips(&sounds.cuts, &sounds.layers, &footage);
        // Only the edit's own cuts carry a custom effect.
        let customs: Vec<Option<&crate::custom_filter::Custom>> = footage
            .iter()
            .enumerate()
            .map(|(index, clip)| {
                (sounds.cuts.get(index) == Some(clip))
                    .then(|| sounds.customs.get(index).and_then(Option::as_ref))
                    .flatten()
            })
            .collect();
        let plan = if sounds.joins.is_empty() {
            None
        } else {
            let mut expected = Vec::with_capacity(jobs.len());
            for (kind, _) in &jobs {
                let seconds = match *kind {
                    PartKind::Cut(index) => match clips[index].cut {
                        Some(cut) => timings[index].played_seconds(cut.start_ms, cut.end_ms),
                        None => probe_duration(&clips[index].path)?,
                    },
                    PartKind::Insert { before_cut } => {
                        let number = expected.iter().filter(|(other, _)| *other == *kind).count();
                        motion
                            .inserts_before(before_cut)
                            .nth(number)
                            .map_or(0.0, |spec| spec.duration_seconds)
                    }
                    PartKind::Scene(_) => 0.0,
                };
                expected.push((*kind, seconds));
            }
            Some(crate::part_transitions::plan(
                &sounds.joins,
                &expected,
                &inserts,
                &sounds.cuts,
                &footage,
            ))
        };
        let groups = plan.as_ref().map(|plan| plan.groups()).unwrap_or_default();
        // The finished video is drawn over again for the video's overlays and for animations over
        // its joins.
        let overlaid = !sounds.overlays.is_empty()
            || sounds
                .joins
                .transitions
                .iter()
                .any(|transition| transition.animation.is_some());
        let joined_again = |job: usize| groups.iter().any(|group| group.contains(&job));
        let render_cut = |index: usize, check: crate::parallel_render::Check<'_>| {
            let clip = &clips[index];
            // A cut drawn over again for the video's overlays is compressed once, then.
            let smooth = overlaid
                || jobs
                    .iter()
                    .position(|(kind, _)| *kind == PartKind::Cut(index))
                    .is_some_and(joined_again);
            let filename = format!("clip-{id}-{index}.mov");
            let mut command = crate::quiet_command(crate::media_tools::ffmpeg());
            command.args([
                "-nostdin",
                "-v",
                "error",
                "-filter_threads",
                "1",
                "-protocol_whitelist",
                "file",
            ]);
            if let Some(cut) = &clip.cut {
                command.args(["-ss", &format!("{}ms", cut.start_ms)]);
            }
            command.arg("-i").arg(&clip.path);
            let audio_source = if let Some(audio) = &clip.audio {
                if let Some(cut) = &clip.cut {
                    command.args(["-ss", &format!("{}ms", cut.start_ms)]);
                }
                command.arg("-i").arg(audio);
                "1:a:0"
            } else if clip.has_audio {
                "0:a:0"
            } else {
                command.args(["-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo"]);
                "1:a:0"
            };
            // The picture is decoded from a few frames early on the cut's grid of frames, and those
            // are dropped, so its first frame is the one the grid picks, as in the extra footage a
            // transition shows beside it, rather than the first decoded.
            let lead = clip.cut.map_or(0.0, |cut| {
                (f64::from(cut.start_ms) * 30.0 / 1000.0 + 1e-6)
                    .floor()
                    .min(3.0)
            });
            let audio_inputs = if audio_source == "0:a:0" { 1 } else { 2 };
            let picture_input = match &clip.cut {
                Some(cut) if lead > 0.0 => {
                    let from = f64::from(cut.start_ms) / 1000.0 - lead / 30.0;
                    command
                        .args(["-ss", &format!("{:.6}", (from * 1e6).floor() / 1e6), "-i"])
                        .arg(&clip.path);
                    audio_inputs
                }
                _ => 0,
            };
            let trim = if picture_input == 0 {
                String::new()
            } else {
                format!(",trim=start_frame={lead},setpts=PTS-STARTPTS")
            };
            let grade = clip
                .cut
                .and_then(|cut| cut.grade)
                .and_then(Grade::clamped)
                .map(Grade::filter)
                .unwrap_or_default();
            let filter = match clip.cut.and_then(|cut| cut.framing).or(default_framing) {
                Some(framing) => framing.filter(
                    *width,
                    *height,
                    clip.cut
                        .map_or(0.0, |cut| f64::from(cut.end_ms - cut.start_ms) / 1000.0),
                ),
                None => fit_filter(*width, *height),
            };
            let overlays: Vec<(&MotionSpec, f64)> = motion.overlays_on(index).collect();
            let specs: Vec<&MotionSpec> = overlays.iter().map(|(spec, _)| *spec).collect();
            // The first run also opens the footage at full speed and its sound; later runs open
            // the previous run's video on one decoding thread.
            let runs = crate::motion_spec::plan_runs(
                crate::render_memory::budget().run_units,
                &specs,
                10,
                3,
            );
            let count = runs.len();
            let run_name = |run: usize| {
                if run + 1 == count {
                    filename.clone()
                } else {
                    format!("clip-{id}-{index}-run-{run}.mov")
                }
            };
            let draw = |run: &[(usize, std::ops::Range<usize>)],
                        first_input: usize,
                        graph: &mut String,
                        inputs: &mut Vec<String>|
             -> io::Result<String> {
                let mut video = "base".to_owned();
                for (number, layers) in run {
                    let (spec, at) = overlays[*number];
                    let first = first_input + inputs.iter().filter(|arg| *arg == "-i").count();
                    video = overlay_graph(
                        spec,
                        (*width, *height),
                        scratch,
                        &format!("o{index}x{number}"),
                        at,
                        &video,
                        (first, layers.clone()),
                        graph,
                        inputs,
                        &images,
                        &fonts,
                    )?;
                }
                Ok(video)
            };
            let encode_threads = crate::render_memory::budget().encode_threads.to_string();
            let decode_threads = crate::render_memory::budget().decode_threads.to_string();
            // Runs before the last keep near-lossless picture and uncompressed sound, as does a
            // cut that is joined again through a transition, so its picture is compressed once.
            let encoding = |last: bool| -> Vec<&str> {
                let mut args = vec!["-c:v", "libx264", "-threads", &encode_threads];
                args.extend(["-pix_fmt", pixel_format]);
                if !last || smooth {
                    args.extend(["-crf", "12"]);
                }
                // Parts keep uncompressed sound; it is compressed once, when they are joined.
                args.extend(["-c:a", "pcm_s16le", "-ar", "48000", "-ac", "2", "-y"]);
                args
            };
            let effects = &looks[index];
            let timing = clip
                .cut
                .map(|cut| (cut.start_ms, cut.end_ms))
                .filter(|_| !timings[index].is_plain());
            let layered = !layers[index].is_empty();
            let retimed = if layered { "pre" } else { "base" };
            let framed = if timing.is_some() { "framed" } else { retimed };
            // A custom effect is tried on the cut's own source first and left out if it fails.
            let custom = customs[index].filter(|custom| {
                let at = clip.cut.map_or(0.0, |cut| f64::from(cut.start_ms) / 1000.0);
                crate::custom_filter::trial(custom, (*width, *height), Some((&clip.path, at)))
                    .is_ok()
            });
            let (framed, after_custom) = match custom {
                Some(_) => ("custom", framed),
                None => (framed, framed),
            };
            let mut graph = if effects.is_plain() {
                format!("[{picture_input}:v]{grade}{filter}{trim}[{framed}];")
            } else {
                let cut = clip
                    .cut
                    .map_or((0, u32::MAX), |cut| (cut.start_ms, cut.end_ms));
                let window = crate::picture_effects::Window {
                    start: f64::from(cut.0) / 1000.0,
                    end: f64::from(cut.1) / 1000.0,
                    offset: f64::from(cut.0) / 1000.0 - lead / 30.0,
                };
                format!(
                    "[{picture_input}:v]{}{trim}[{framed}];",
                    crate::picture_effects::graph(
                        effects,
                        &grade,
                        clip.cut.and_then(|cut| cut.framing).or(default_framing),
                        (*width, *height),
                        clip.size,
                        window,
                        &format!("e{index}"),
                    )
                )
            };
            if let Some(custom) = custom {
                graph.push_str(&format!(
                    "[custom]{}[{after_custom}];",
                    crate::custom_filter::chain(custom, (*width, *height))
                ));
            }
            // A retimed cut's sound is retimed with its picture, in the same graph.
            if let Some(range) = timing {
                graph.push_str(&timings[index].graph(
                    range,
                    ("framed", audio_source),
                    (retimed, "timed"),
                    &format!("t{index}"),
                ));
                graph.push(';');
                let played = (timings[index].played_seconds(range.0, range.1) * 1000.0).round();
                graph.push_str(&format!(
                    "[timed]{}[audio];",
                    cut_audio_filter(played as u32)
                ));
            }
            let mut inputs = Vec::new();
            let first_input = audio_inputs + usize::from(picture_input != 0);
            if layered {
                let played = clip.cut.map_or(0.0, |cut| {
                    timings[index].played_seconds(cut.start_ms, cut.end_ms)
                });
                let mut opened = Vec::new();
                for layer in &layers[index] {
                    let path = dunce::canonicalize(asset_path(root, workspace, layer.asset_id))
                        .map_err(crate::because("A picture laid over a cut is missing"))?;
                    let size = crate::cut_layers::picture_size(&path)?;
                    let number =
                        first_input + inputs.iter().filter(|arg: &&String| *arg == "-i").count();
                    let seconds = f64::from(layer.to_ms.saturating_sub(layer.from_ms)) / 1000.0;
                    inputs.extend(crate::cut_layers::input(layer, &path, seconds + 0.1));
                    opened.push((number, size));
                }
                graph.push_str(&crate::cut_layers::graph(
                    &layers[index],
                    &opened,
                    (*width, *height),
                    played,
                    ("pre", "base"),
                    &format!("c{index}"),
                ));
                graph.push(';');
            }
            let video = draw(&runs[0], first_input, &mut graph, &mut inputs)?;
            graph.push_str(&format!("[{video}]null[video]"));
            command.args(&inputs).current_dir(scratch);
            if let Some(cut) = &clip.cut {
                let played = timings[index].played_seconds(cut.start_ms, cut.end_ms);
                command.args(["-t", &format!("{}ms", (played * 1000.0).round())]);
            }
            let audio_filter = clip.cut.as_ref().map_or_else(
                || "apad".to_owned(),
                |cut| cut_audio_filter(cut.end_ms - cut.start_ms),
            );
            let (audio_map, audio_filter): (&str, &[&str]) = if timing.is_some() {
                ("[audio]", &[])
            } else {
                (audio_source, &["-af", &audio_filter])
            };
            let graph = crate::motion_spec::graph_argument(
                scratch,
                &format!("clip-{id}-{index}-0"),
                graph,
            )?;
            command
                .args(["-map", "[video]", "-map", audio_map])
                .args(&graph)
                .args(audio_filter)
                .arg("-shortest")
                .args(encoding(count == 1))
                .arg(scratch.join(run_name(0)));
            run_command(&mut command, "normalizing a source clip", &mut *check)?;
            for (number, run) in runs.iter().enumerate().skip(1) {
                let previous = scratch.join(run_name(number - 1));
                let mut graph = "[0:v]null[base];".to_owned();
                let mut inputs = Vec::new();
                let video = draw(run, 1, &mut graph, &mut inputs)?;
                graph.push_str(&format!("[{video}]null[video]"));
                let graph = crate::motion_spec::graph_argument(
                    scratch,
                    &format!("clip-{id}-{index}-{number}"),
                    graph,
                )?;
                let mut command = crate::quiet_command(crate::media_tools::ffmpeg());
                command
                    .args([
                        "-nostdin",
                        "-v",
                        "error",
                        "-filter_threads",
                        "1",
                        "-threads",
                        &decode_threads,
                        "-i",
                    ])
                    .arg(&previous)
                    .args(&inputs)
                    .current_dir(scratch)
                    .args(["-map", "[video]", "-map", "0:a:0"])
                    .args(&graph)
                    .args(encoding(number + 1 == count))
                    .arg(scratch.join(run_name(number)));
                let made = run_command(
                    &mut command,
                    "drawing animations over a source clip",
                    &mut *check,
                );
                let _ = fs::remove_file(previous);
                made?;
            }
            Ok::<(), Box<dyn Error>>(())
        };
        // Source frames from `from` seconds for `seconds`, framed as the cut is at its start or
        // end, for a transition to play into or out of the cut. `from` is on the cut's own grid of
        // frames, so the handle's frames continue the cut's without repeating or skipping one.
        let render_handle = |index: usize,
                             (from, seconds): (f64, f64),
                             at_end: bool,
                             name: &str,
                             check: crate::parallel_render::Check<'_>|
         -> Result<f64, Box<dyn Error>> {
            let clip = &clips[index];
            let grade = clip
                .cut
                .and_then(|cut| cut.grade)
                .and_then(Grade::clamped)
                .map(Grade::filter)
                .unwrap_or_default();
            let filter = match clip.cut.and_then(|cut| cut.framing).or(default_framing) {
                Some(framing) => framing.held(at_end).filter(*width, *height, 0.0),
                None => fit_filter(*width, *height),
            };
            let effects = &looks[index];
            let picture = if effects.is_plain() {
                format!("{grade}{filter}")
            } else {
                let cut = clip
                    .cut
                    .map_or((0, u32::MAX), |cut| (cut.start_ms, cut.end_ms));
                crate::picture_effects::graph(
                    effects,
                    &grade,
                    clip.cut.and_then(|cut| cut.framing).or(default_framing),
                    (*width, *height),
                    clip.size,
                    crate::picture_effects::Window {
                        start: f64::from(cut.0) / 1000.0,
                        end: f64::from(cut.1) / 1000.0,
                        offset: from - (from * 30.0 + 1e-6).floor().min(3.0) / 30.0,
                    },
                    "h",
                )
            };
            // Decoding starts a few frames early on the same grid, and those frames are dropped:
            // a piece's first frame is otherwise the first decoded one, not the one the grid picks.
            let lead = (from * 30.0 + 1e-6).floor().min(3.0);
            let picture = format!("{picture},trim=start_frame={lead},setpts=PTS-STARTPTS");
            let threads = crate::render_memory::budget().encode_threads.to_string();
            let mut command = crate::quiet_command(crate::media_tools::ffmpeg());
            command
                .args(["-nostdin", "-v", "error", "-protocol_whitelist", "file"])
                // Rounded down, so a source frame exactly where decoding starts is kept.
                .args([
                    "-ss",
                    &format!("{:.6}", ((from - lead / 30.0) * 1e6).floor() / 1e6),
                    "-i",
                ])
                .arg(&clip.path)
                .args(["-an", "-vf", &picture])
                .args(["-frames:v", &format!("{:.0}", seconds * 30.0)])
                .args(["-c:v", "libx264", "-crf", "12", "-threads", &threads])
                .args(["-pix_fmt", pixel_format, "-y"])
                .arg(scratch.join(name));
            run_command(&mut command, "extending a cut for a transition", check)?;
            // A source that ends sooner gives fewer frames, or none: the cut then holds its edge.
            match probe_duration(&scratch.join(name)) {
                Ok(seconds) if seconds > 0.0 => Ok(seconds),
                _ => {
                    let _ = fs::remove_file(scratch.join(name));
                    Ok(0.0)
                }
            }
        };
        let frame = 1.0 / 30.0;
        let whole_frames = |seconds: f64| (seconds / frame + 1e-6).floor() * frame;
        let rendered = crate::parallel_render::render_parts(
            jobs.len(),
            &|job, check| {
                let (kind, name) = &jobs[job];
                let mut handles = (0.0, 0.0);
                match *kind {
                    PartKind::Cut(index) => {
                        render_cut(index, &mut *check)?;
                        // A retimed cut holds its first and last frames through a transition: the
                        // source around it plays at another speed or the other way. So do cuts
                        // with layers or a custom effect, which the frames around them lack.
                        let (into, out) = plan
                            .as_ref()
                            .filter(|_| {
                                joined_again(job)
                                    && timings[index].is_plain()
                                    && layers[index].is_empty()
                                    && customs[index].is_none()
                            })
                            .map_or((0.0, 0.0), |plan| plan.around(job));
                        let (start_ms, end_ms) = clips[index]
                            .cut
                            .map_or((0, u32::MAX), |cut| (cut.start_ms, cut.end_ms));
                        let start = f64::from(start_ms) / 1000.0;
                        let before = whole_frames((into / 2.0).min(start));
                        if before >= frame {
                            handles.0 = render_handle(
                                index,
                                ((start - before).max(0.0), before),
                                false,
                                &format!("before-{name}"),
                                &mut *check,
                            )?;
                        }
                        if out > 0.0 && end_ms != u32::MAX {
                            // The cut ends after its last whole frame, where the next would show.
                            let shown =
                                (f64::from(end_ms - start_ms) * 30.0 / 1000.0 - 1e-6).ceil();
                            let next = start + shown * frame;
                            let left = probe_duration(&clips[index].path)? - next;
                            let after = whole_frames((out / 2.0).min(left));
                            if after >= frame {
                                handles.1 = render_handle(
                                    index,
                                    (next, after),
                                    true,
                                    &format!("after-{name}"),
                                    &mut *check,
                                )?;
                            }
                        }
                    }
                    PartKind::Insert { before_cut } => {
                        let number = jobs[..job]
                            .iter()
                            .filter(|(other, _)| *other == *kind)
                            .count();
                        let spec = motion
                            .inserts_before(before_cut)
                            .nth(number)
                            .ok_or_else(|| io::Error::other("An insert went missing"))?;
                        render_spec(
                            spec,
                            (*width, *height),
                            scratch,
                            name,
                            &images,
                            &fonts,
                            check,
                        )?;
                    }
                    PartKind::Scene(_) => {}
                }
                Ok((probe_duration(&scratch.join(name))?, handles))
            },
            &mut check,
        )?;
        let lengths: Vec<f64> = rendered.iter().map(|(length, _)| *length).collect();
        let mut manifest = String::new();
        let mut parts = Vec::with_capacity(jobs.len());
        let mut kinds = Vec::with_capacity(jobs.len());
        let mut spans = Vec::with_capacity(clips.len());
        for ((kind, name), &length) in jobs.iter().zip(&lengths) {
            if matches!(kind, PartKind::Cut(_)) {
                spans.push((parts.iter().sum::<f64>(), length));
            }
            parts.push(length);
            kinds.push(*kind);
            manifest.push_str(&format!("file {name}\n"));
        }
        let list = scratch.join(format!("{id}.ffconcat"));
        fs::write(&list, manifest).io_step("Writing a file")?;
        let mut shifts = crate::sound_joins::plan(
            &sounds.shifts,
            &kinds
                .iter()
                .copied()
                .zip(lengths.iter().copied())
                .collect::<Vec<_>>(),
            &inserts,
            &sounds.cuts,
            &footage,
        );
        // A retimed cut's sound no longer lines up with its source, so its joins stay straight.
        let retimed = |part: usize| matches!(kinds.get(part), Some(PartKind::Cut(index)) if !timings[*index].is_plain());
        for (join, shift) in shifts.iter_mut().enumerate() {
            if retimed(join) || retimed(join + 1) {
                *shift = 0.0;
            }
        }
        let heard = crate::sound_joins::heard(
            &kinds,
            &shifts,
            &crate::sound_joins::levels_for(&sounds.cuts, &sounds.levels, &footage),
        );
        // Parts heard as rendered keep the parts' own sound, joined as it was.
        let rebuilt = if heard.iter().all(crate::sound_joins::Heard::is_plain) {
            None
        } else {
            Some(self.rebuild_sound(scratch, *id, &jobs, &lengths, &heard, clips)?)
        };
        // Parts joined through transitions are rendered together, picture only; their sound
        // keeps the straight cuts.
        let pictures = match &plan {
            Some(plan) if !groups.is_empty() => {
                let files = crate::parallel_render::render_parts(
                    groups.len(),
                    &|number, check| {
                        let group = groups[number].clone();
                        let pieces = group
                            .clone()
                            .map(|at| {
                                let (into, out) = plan.around(at);
                                let (into, out) = (
                                    if at == group.start { 0.0 } else { into },
                                    if at + 1 == group.end { 0.0 } else { out },
                                );
                                let (before, after) = rendered[at].1;
                                let name = &jobs[at].1;
                                let mut names = Vec::new();
                                if before > 0.0 {
                                    names.push(format!("before-{name}"));
                                }
                                names.push(name.clone());
                                if after > 0.0 {
                                    names.push(format!("after-{name}"));
                                }
                                crate::scene_transitions::Piece {
                                    names,
                                    length: before + lengths[at] + after,
                                    pads: (
                                        (into / 2.0 - before).max(0.0),
                                        (out / 2.0 - after).max(0.0),
                                    ),
                                }
                            })
                            .collect();
                        let look = crate::scene_transitions::Look {
                            pixel_format,
                            fade_in: if group.start == 0 { plan.fade_in } else { 0.0 },
                            fade_out: if group.end == jobs.len() {
                                plan.fade_out
                            } else {
                                0.0
                            },
                        };
                        let threads = crate::render_memory::budget().encode_threads.to_string();
                        let mut encode: Vec<String> = [
                            "-c:v",
                            "libx264",
                            "-threads",
                            &threads,
                            "-pix_fmt",
                            pixel_format,
                        ]
                        .map(String::from)
                        .to_vec();
                        if overlaid {
                            encode.extend(["-crf".to_owned(), "12".to_owned()]);
                        }
                        let output = format!("group-{id}-{number}.mov");
                        crate::scene_transitions::join_footage(
                            scratch,
                            pieces,
                            &plan.seconds[group.start..group.end - 1],
                            &plan.kinds[group.start..group.end - 1],
                            (*width, *height),
                            look,
                            (&output, &encode),
                            check,
                        )?;
                        Ok(output)
                    },
                    &mut check,
                )?;
                let mut manifest = String::new();
                for (at, (_, name)) in jobs.iter().enumerate() {
                    match groups.iter().position(|group| group.contains(&at)) {
                        Some(number) if groups[number].start == at => {
                            manifest.push_str(&format!("file {}\n", files[number]));
                        }
                        Some(_) => {}
                        None => manifest.push_str(&format!("file {name}\n")),
                    }
                }
                let pictures = scratch.join(format!("{id}-pictures.ffconcat"));
                fs::write(&pictures, manifest).io_step("Writing a file")?;
                Some(pictures)
            }
            _ => None,
        };
        let mut command = crate::quiet_command(crate::media_tools::ffmpeg());
        command.args(["-nostdin", "-v", "error"]);
        let sound = rebuilt.as_ref().unwrap_or(&list);
        let picture = pictures.as_ref().unwrap_or(&list);
        for input in [Some(picture), (sound != picture).then_some(sound)]
            .into_iter()
            .flatten()
        {
            command
                .args([
                    "-protocol_whitelist",
                    "file",
                    "-f",
                    "concat",
                    "-safe",
                    "1",
                    "-i",
                ])
                .arg(input);
        }
        if sound != picture {
            command.args(["-map", "0:v:0", "-map", "1:a:0"]);
        }
        command
            // The parts' sound is uncompressed: compressing each part on its own adds encoder
            // padding at every join, which drifts the sound early by about 24 ms a cut.
            .args(["-c:v", "copy", "-c:a", "aac", "-ar", "48000", "-ac", "2"])
            .args(["-movflags", "+faststart", "-y"])
            .arg(scratch.join(format!("{id}-joined.mp4")));
        self.run(&mut command, "joining source clips")?;
        let output = scratch.join(format!("{id}.mp4"));
        let mut joined = scratch.join(format!("{id}-joined.mp4"));
        // A cue starts inside its cut, at least half a second before the cut ends.
        let placed: Vec<(f64, &AudioCue)> = cues
            .iter()
            .filter_map(|cue| {
                let (cut, at) = cue_position(cue, clips)?;
                let &(start, length) = spans.get(cut)?;
                Some((start + at.clamp(0.0, (length - 0.5).max(0.0)), cue))
            })
            .collect();
        if !placed.is_empty() {
            let cued = scratch.join(format!("{id}-cued.mp4"));
            self.lay_cues(&joined, &placed, &cued)?;
            joined = cued;
        }
        if sounds.room_tone {
            let toned = scratch.join(format!("{id}-toned.mp4"));
            if self.lay_room_tone(scratch, &joined, (&parts, &kinds), clips, &toned)? {
                joined = toned;
            }
        }
        // With every cut muted the music and placed sounds are the video's sound, so they are
        // mastered with it instead of laid under silence mastered first.
        let silent = kinds
            .iter()
            .zip(&heard)
            .filter(|(kind, _)| matches!(kind, PartKind::Cut(_)))
            .all(|(_, part)| part.muted)
            && heard.iter().any(|part| part.muted);
        match music {
            Some(music) if silent => self.lay_music(&joined, music, &output)?,
            Some(music) => {
                let mastered = scratch.join(format!("{id}-mastered.mp4"));
                self.master_audio(&joined, &mastered)?;
                self.lay_music(&mastered, music, &output)?;
                fs::remove_file(mastered).io_step("Removing a file")?;
            }
            None if silent => fs::rename(&joined, &output).io_step("Moving a file")?,
            None => self.master_audio(&joined, &output)?,
        }
        if !sounds.placed.is_empty() {
            self.lay_sounds(&output, &parts, &kinds, &inserts, &footage, sounds)?;
        }
        if silent {
            let unmastered = scratch.join(format!("{id}-unmastered.mp4"));
            fs::rename(&output, &unmastered).io_step("Moving a file")?;
            self.master_audio(&unmastered, &output)?;
        }
        if let Some(plan) = plan
            .as_ref()
            .filter(|plan| plan.fade_in > 0.0 || plan.fade_out > 0.0)
        {
            self.fade_sound(&output, plan.fade_in, plan.fade_out, parts.iter().sum())?;
        }
        let laid_out: Vec<(PartKind, f64)> =
            kinds.iter().copied().zip(parts.iter().copied()).collect();
        let over_joins: Vec<(&MotionSpec, f64)> = crate::part_transitions::drawn(
            &sounds.joins,
            &laid_out,
            &inserts,
            (&sounds.cuts, &footage),
            |animation| {
                motion
                    .animations
                    .get(&animation)
                    .map(|spec| spec.duration_seconds)
            },
        )
        .into_iter()
        .filter_map(|drawn| Some((motion.animations.get(&drawn.animation)?, drawn.start)))
        .collect();
        if !over_joins.is_empty() {
            self.draw_over_joins(
                scratch,
                &output,
                &over_joins,
                (*width, *height, pixel_format),
                parts.iter().sum(),
                !sounds.overlays.is_empty(),
                (&images, &fonts),
            )?;
        }
        if !sounds.overlays.is_empty() {
            self.draw_overlays(
                root,
                scratch,
                &output,
                (&parts, &kinds, &inserts),
                &footage,
                sounds,
                (*width, *height, pixel_format),
                fonts.colors().first().map(String::as_str),
            )?;
        }
        let mut check = self.check_render(&output, &parts, &kinds)?;
        check.sound_shifts = check
            .joins
            .iter()
            .zip(&shifts)
            .filter(|(_, seconds)| **seconds != 0.0)
            .map(|(&at, &seconds)| (at, seconds))
            .collect();
        if let Some(plan) = &plan {
            check.transitions = check
                .joins
                .iter()
                .zip(plan.seconds.iter().zip(&plan.kinds))
                .filter(|(_, (seconds, _))| **seconds > 0.0)
                .map(|(&at, (&seconds, &kind))| (at, kind, seconds))
                .collect();
        }
        Ok(check)
    }

    /// Writes the sound of a footage video whose parts are heard as `heard` says, as a concat list
    /// of one sample-exact piece per part. A part whose sound starts or ends elsewhere is cut
    /// again from its source, or its own sound trimmed for an animation; every boundary falls on
    /// the sample the plain join would put it, moved by the shift.
    fn rebuild_sound(
        &self,
        scratch: &Path,
        id: i64,
        jobs: &[(PartKind, String)],
        lengths: &[f64],
        heard: &[crate::sound_joins::Heard],
        clips: &[RenderClip],
    ) -> Result<PathBuf, Box<dyn Error>> {
        const RATE: f64 = 48000.0;
        let samples = |seconds: f64| (seconds * RATE).round() as i64;
        let mut bounds = vec![0];
        let mut elapsed = 0.0;
        for length in lengths {
            elapsed += length;
            bounds.push(samples(elapsed));
        }
        let mut manifest = String::new();
        for (at, ((kind, name), part)) in jobs.iter().zip(heard).enumerate() {
            let count = bounds[at + 1] + samples(part.tail) - bounds[at] - samples(part.head);
            if count <= 0 {
                return Err(io::Error::other("A part's sound was shifted away").into());
            }
            let seconds = count as f64 / RATE;
            let piece = format!("sound-{id}-{at}.wav");
            let mut command = crate::quiet_command(crate::media_tools::ffmpeg());
            command
                .args(["-nostdin", "-v", "error"])
                .current_dir(scratch);
            let mut filter = Vec::new();
            let recut = match *kind {
                PartKind::Cut(index) if part.head != 0.0 || part.tail != 0.0 => Some(&clips[index]),
                _ => None,
            };
            if let Some(clip) = recut {
                let start =
                    clip.cut.map_or(0.0, |cut| f64::from(cut.start_ms) / 1000.0) + part.head;
                // A J cut never reaches before its source; any gap left is silence.
                let lead = (-start).max(0.0);
                command.args(["-ss", &format!("{:.6}", start.max(0.0))]);
                command.args(["-t", &format!("{:.6}", seconds + 1.0)]);
                match (&clip.audio, clip.has_audio) {
                    (Some(audio), _) => command.arg("-i").arg(audio),
                    (None, true) => command.arg("-i").arg(&clip.path),
                    (None, false) => {
                        command.args(["-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo"])
                    }
                };
                filter.push("aformat=sample_rates=48000:channel_layouts=stereo".to_owned());
                if lead > 0.0 {
                    filter.push(format!("adelay=delays={}:all=1", (lead * 1000.0).round()));
                }
                filter.push(cut_audio_filter((seconds * 1000.0).round() as u32));
            } else {
                command.arg("-i").arg(name);
                filter.push("aformat=sample_rates=48000:channel_layouts=stereo".to_owned());
                if part.head > 0.0 {
                    filter.push(format!(
                        "atrim=start_sample={},asetpts=PTS-STARTPTS,afade=t=in:d=0.03",
                        samples(part.head)
                    ));
                }
                if part.tail < 0.0 {
                    filter.push(format!(
                        "afade=t=out:st={:.6}:d=0.03",
                        (seconds - 0.03).max(0.0)
                    ));
                }
                filter.push("apad".to_owned());
            }
            if part.muted {
                filter.push("volume=0".to_owned());
            } else if part.gain_db != 0.0 {
                filter.push(format!("volume={:.1}dB", part.gain_db));
            }
            filter.push(format!("atrim=end_sample={count}"));
            command
                .args(["-map", "0:a:0", "-af", &filter.join(",")])
                .args(["-c:a", "pcm_s16le", "-ar", "48000", "-ac", "2", "-y"])
                .arg(&piece);
            self.run(&mut command, "shifting the sound of a cut")?;
            manifest.push_str(&format!("file {piece}\n"));
        }
        let list = scratch.join(format!("{id}-sound.ffconcat"));
        fs::write(&list, manifest).io_step("Writing a file")?;
        Ok(list)
    }

    /// Lays the footage's room tone under each inserted animation of `video` into `output`.
    /// Returns false, writing nothing, when there is no insert or no pause long enough to loop.
    fn lay_room_tone(
        &self,
        scratch: &Path,
        video: &Path,
        (parts, kinds): (&[f64], &[PartKind]),
        clips: &[RenderClip],
        output: &Path,
    ) -> Result<bool, Box<dyn Error>> {
        let mut at = 0.0;
        let mut gaps = Vec::new();
        for (kind, length) in kinds.iter().zip(parts) {
            if matches!(kind, PartKind::Insert { .. }) && *length > 0.1 {
                gaps.push((at, *length));
            }
            at += length;
        }
        if gaps.is_empty() {
            return Ok(false);
        }
        let mut renewed = Instant::now();
        let mut stretch = None;
        for clip in clips {
            let source = match (&clip.audio, clip.has_audio) {
                (Some(audio), _) => audio,
                (None, true) => &clip.path,
                (None, false) => continue,
            };
            let mut keep_alive = || {
                self.keep_lease(&mut renewed)
                    .map_err(|error| io::Error::other(error.to_string()))
            };
            if let Some(found) = crate::room_tone::quietest_stretch(source, &mut keep_alive)? {
                stretch = Some((source.clone(), found));
                break;
            }
        }
        let Some((source, stretch)) = stretch else {
            return Ok(false);
        };
        let tone = scratch.join("room-tone.wav");
        self.run(
            crate::quiet_command(crate::media_tools::ffmpeg())
                .args(["-nostdin", "-v", "error", "-protocol_whitelist", "file"])
                .args(["-ss", &format!("{:.3}", stretch.start), "-t"])
                .arg(format!("{:.3}", stretch.end - stretch.start))
                .arg("-i")
                .arg(&source)
                .args(["-vn", "-ac", "2", "-ar", "48000", "-c:a", "pcm_s16le", "-y"])
                .arg(&tone),
            "taking the room tone",
        )?;
        let fade = 0.05;
        let mut graph = format!("[1:a]asplit={}", gaps.len());
        for index in 0..gaps.len() {
            graph.push_str(&format!("[r{index}]"));
        }
        graph.push(';');
        for (index, (start, length)) in gaps.iter().enumerate() {
            graph.push_str(&format!(
                "[r{index}]atrim=duration={length:.6},afade=t=in:d={fade},afade=t=out:st={:.6}:d={fade},\
                 adelay=delays={}:all=1[t{index}];",
                (length - fade).max(0.0),
                (start * 1000.0).round(),
            ));
        }
        graph.push_str("[0:a]");
        for index in 0..gaps.len() {
            graph.push_str(&format!("[t{index}]"));
        }
        graph.push_str(&format!(
            "amix=inputs={}:duration=first:normalize=0[sound]",
            gaps.len() + 1
        ));
        self.run(
            crate::quiet_command(crate::media_tools::ffmpeg())
                .args([
                    "-nostdin",
                    "-v",
                    "error",
                    "-protocol_whitelist",
                    "file",
                    "-i",
                ])
                .arg(video)
                .args(["-stream_loop", "-1", "-i"])
                .arg(&tone)
                .args(["-filter_complex", &graph])
                .args(["-map", "0:v:0", "-map", "[sound]", "-c:v", "copy"])
                .args([
                    "-c:a",
                    "aac",
                    "-ar",
                    "48000",
                    "-ac",
                    "2",
                    "-movflags",
                    "+faststart",
                    "-y",
                ])
                .arg(output),
            "laying the room tone",
        )?;
        Ok(true)
    }

    /// Draws the animations placed over the joins (each with the second it starts) over the
    /// finished `video`, `seconds` long, copying its sound. Like animations over a cut, they are
    /// drawn in runs that fit the memory budget. `again` keeps the picture near-lossless for the
    /// video-wide overlays drawn next.
    #[allow(clippy::too_many_arguments)]
    fn draw_over_joins(
        &self,
        scratch: &Path,
        video: &Path,
        placed: &[(&MotionSpec, f64)],
        (width, height, pixel_format): (u32, u32, &str),
        seconds: f64,
        again: bool,
        (images, fonts): (
            &dyn Fn(i64) -> Option<PathBuf>,
            &crate::brand_fonts::BrandKit,
        ),
    ) -> Result<(), Box<dyn Error>> {
        let specs: Vec<&MotionSpec> = placed.iter().map(|(spec, _)| *spec).collect();
        let runs =
            crate::motion_spec::plan_runs(crate::render_memory::budget().run_units, &specs, 3, 3);
        let threads = crate::render_memory::budget().encode_threads.to_string();
        let stem = video.file_stem().unwrap_or_default().to_string_lossy();
        for (number, run) in runs.iter().enumerate() {
            let staged = video.with_extension(format!("joins-{number}.mp4"));
            fs::rename(video, &staged).io_step("Moving a file")?;
            let mut graph = "[0:v]null[base];".to_owned();
            let mut inputs = Vec::new();
            let mut current = "base".to_owned();
            for (index, layers) in run {
                let (spec, at) = placed[*index];
                let first = 1 + inputs.iter().filter(|arg| *arg == "-i").count();
                current = overlay_graph(
                    spec,
                    (width, height),
                    scratch,
                    &format!("j{index}"),
                    at,
                    &current,
                    (first, layers.clone()),
                    &mut graph,
                    &mut inputs,
                    images,
                    fonts,
                )?;
            }
            graph.push_str(&format!("[{current}]null[video]"));
            let mut command = crate::quiet_command(crate::media_tools::ffmpeg());
            command
                .args([
                    "-nostdin",
                    "-v",
                    "error",
                    "-protocol_whitelist",
                    "file",
                    "-i",
                ])
                .arg(&staged)
                .args(&inputs)
                .args(crate::motion_spec::graph_argument(
                    scratch,
                    &format!("joins-{stem}-{number}"),
                    graph,
                )?)
                .args(["-map", "[video]", "-map", "0:a:0?", "-c:a", "copy"])
                .args([
                    "-c:v",
                    "libx264",
                    "-threads",
                    &threads,
                    "-pix_fmt",
                    pixel_format,
                ]);
            if again || number + 1 < runs.len() {
                command.args(["-crf", "12"]);
            }
            command
                .args(["-frames:v", &format!("{:.0}", seconds * 30.0)])
                .args(["-movflags", "+faststart", "-y"])
                .arg(video)
                .current_dir(scratch);
            let made = self.run(&mut command, "drawing animations over the video's joins");
            let _ = fs::remove_file(&staged);
            made?;
        }
        Ok(())
    }

    /// Fades `video`'s sound in over its first `fade_in` seconds and out over its last `fade_out`,
    /// in step with its picture fading from and to black.
    /// Draws the edit's video-wide overlays over the finished `video` on its own timeline,
    /// copying its sound.
    #[allow(clippy::too_many_arguments)]
    fn draw_overlays(
        &self,
        root: &Path,
        scratch: &Path,
        video: &Path,
        (parts, kinds, inserts): (&[f64], &[PartKind], &[usize]),
        clips: &[(i64, u32, u32)],
        sounds: &EditTimeline,
        (width, height, pixel_format): (u32, u32, &str),
        brand_color: Option<&str>,
    ) -> Result<(), Box<dyn Error>> {
        let overlays = &sounds.overlays;
        let mut at = 0.0;
        let timeline: Vec<RenderedPart> = kinds
            .iter()
            .zip(parts)
            .map(|(&kind, &length)| {
                let start = at;
                at += length;
                RenderedPart {
                    kind,
                    start,
                    end: at,
                }
            })
            .collect();
        let layout = crate::soundtrack::Layout {
            parts: &timeline,
            inserts,
            cuts: &sounds.cuts,
            clips,
        };
        let mut command = crate::quiet_command(crate::media_tools::ffmpeg());
        // The joined video's parts may differ in colour tags. FFmpeg would rebuild the graph where
        // they change and restart the logo input, so the logo would drop out for a few frames.
        command.args([
            "-nostdin",
            "-v",
            "error",
            "-protocol_whitelist",
            "file",
            "-reinit_filter",
            "0",
            "-i",
        ]);
        let staged = video.with_extension("plain.mp4");
        fs::rename(video, &staged).io_step("Moving a file")?;
        command.arg(&staged);
        let mut logo = None;
        if let Some(chosen) = &overlays.logo {
            let path = dunce::canonicalize(asset_path(root, self.workspace_id, chosen.asset_id))
                .io_step("Finding the logo image")?;
            let size = crate::cut_layers::picture_size(&path)?;
            command
                .args(["-loop", "1", "-framerate", "30", "-i"])
                .arg(&path);
            logo = Some((1, size));
        }
        let font = crate::motion_spec::font_name(
            crate::brand_fonts::FontRole::Heading,
            crate::brand_fonts::FontWeight::Bold,
        );
        let drawing = crate::video_overlays::Drawing {
            logo,
            font: &font,
            brand_color,
        };
        let graph = crate::video_overlays::graph(overlays, &layout, (width, height), &drawing);
        let threads = crate::render_memory::budget().encode_threads.to_string();
        command
            .args(crate::motion_spec::graph_argument(
                scratch,
                &format!(
                    "overlays-{}",
                    video.file_stem().unwrap_or_default().to_string_lossy()
                ),
                graph,
            )?)
            .args(["-map", "[video]", "-map", "0:a:0?", "-c:a", "copy"])
            .args([
                "-c:v",
                "libx264",
                "-threads",
                &threads,
                "-pix_fmt",
                pixel_format,
            ])
            .args(["-frames:v", &format!("{:.0}", at * 30.0)])
            .args(["-movflags", "+faststart", "-y"])
            .arg(video)
            .current_dir(scratch);
        let made = self.run(&mut command, "drawing the video's overlays");
        let _ = fs::remove_file(&staged);
        made
    }

    fn fade_sound(
        &self,
        video: &Path,
        fade_in: f64,
        fade_out: f64,
        seconds: f64,
    ) -> Result<(), Box<dyn Error>> {
        let mut fades = Vec::new();
        if fade_in > 0.0 {
            fades.push(format!("afade=t=in:st=0:d={fade_in:.4}"));
        }
        if fade_out > 0.0 {
            fades.push(format!(
                "afade=t=out:st={:.4}:d={fade_out:.4}",
                (seconds - fade_out).max(0.0)
            ));
        }
        let staged = video.with_extension("unfaded.mp4");
        fs::rename(video, &staged).io_step("Moving a file")?;
        let made = self.run(
            crate::quiet_command(crate::media_tools::ffmpeg())
                .args([
                    "-nostdin",
                    "-v",
                    "error",
                    "-protocol_whitelist",
                    "file",
                    "-i",
                ])
                .arg(&staged)
                .args(["-map", "0:v:0", "-map", "0:a:0", "-c:v", "copy"])
                .args(["-af", &fades.join(",")])
                .args(["-c:a", "aac", "-ar", "48000", "-ac", "2"])
                .args(["-movflags", "+faststart", "-y"])
                .arg(video),
            "fading the sound in and out",
        );
        let _ = fs::remove_file(&staged);
        made
    }

    /// Lays the edit's placed sounds over `video`, replacing it, on the timeline its parts make.
    fn lay_sounds(
        &self,
        video: &Path,
        parts: &[f64],
        kinds: &[PartKind],
        inserts: &[usize],
        clips: &[(i64, u32, u32)],
        sounds: &EditTimeline,
    ) -> Result<(), Box<dyn Error>> {
        let mut at = 0.0;
        let timeline: Vec<RenderedPart> = kinds
            .iter()
            .zip(parts)
            .map(|(&kind, &length)| {
                let start = at;
                at += length;
                RenderedPart {
                    kind,
                    start,
                    end: at,
                }
            })
            .collect();
        let layout = crate::soundtrack::Layout {
            parts: &timeline,
            inserts,
            cuts: &sounds.cuts,
            clips,
        };
        let laid = crate::soundtrack::lay(&sounds.placed, &layout);
        if laid.is_empty() {
            return Ok(());
        }
        let staged = video.with_extension("unplaced.mp4");
        fs::rename(video, &staged).io_step("Moving a file")?;
        let trimmed = tempfile::tempdir()?;
        let mut command = crate::quiet_command(crate::media_tools::ffmpeg());
        command
            .args([
                "-nostdin",
                "-v",
                "error",
                "-protocol_whitelist",
                "file",
                "-i",
            ])
            .arg(&staged);
        for (index, sound) in laid.iter().enumerate() {
            if sound.role == crate::soundtrack::Role::Effect {
                command.arg("-i").arg(&sound.path);
            } else {
                // Generated tracks often end in silence, which would leave gaps where they loop.
                let track = trimmed.path().join(format!("{index}.wav"));
                self.trim_silence(&sound.path, &track)?;
                command.args(["-stream_loop", "-1", "-i"]).arg(track);
            }
        }
        let made = self.run(
            command
                .arg("-filter_complex")
                .arg(crate::soundtrack::mix_graph(&laid))
                .args(["-map", "0:v:0", "-map", "[audio]", "-c:v", "copy"])
                .args(["-c:a", "aac", "-ar", "48000", "-ac", "2"])
                .args(["-movflags", "+faststart", "-y"])
                .arg(video),
            "placing sounds on the timeline",
        );
        let _ = fs::remove_file(&staged);
        made
    }

    /// Lays voice-over lines and sound effects, each at its start in seconds, over `input`'s audio.
    fn lay_cues(
        &self,
        input: &Path,
        cues: &[(f64, &AudioCue)],
        output: &Path,
    ) -> Result<(), Box<dyn Error>> {
        let mut command = crate::quiet_command(crate::media_tools::ffmpeg());
        command
            .args([
                "-nostdin",
                "-v",
                "error",
                "-protocol_whitelist",
                "file",
                "-i",
            ])
            .arg(input);
        let mut laid: Vec<(f64, CueSound, PathBuf)> = cues
            .iter()
            .map(|(at, cue)| {
                let sound = if cue.voice {
                    CueSound::Voice
                } else {
                    CueSound::Effect
                };
                (*at, sound, cue.path.clone())
            })
            .collect();
        let directory = output.parent().unwrap_or(Path::new("."));
        if laid.len() > CUE_BATCH {
            let seconds = probe_duration(input)?;
            let mut tracks = Vec::new();
            for (voice, kind, name) in [
                (true, CueSound::Voices, "voices"),
                (false, CueSound::Effects, "effects"),
            ] {
                let group: Vec<_> = laid
                    .iter()
                    .filter(|(_, sound, _)| sound.voice() == voice)
                    .cloned()
                    .collect();
                if !group.is_empty() {
                    let track = self.premix(group, kind, seconds, directory, name)?;
                    tracks.push((0.0, kind, track));
                }
            }
            laid = tracks;
        }
        for (_, _, path) in &laid {
            command.arg("-i").arg(path);
        }
        let timing: Vec<(f64, CueSound)> =
            laid.iter().map(|(at, sound, _)| (*at, *sound)).collect();
        let graph = crate::motion_spec::graph_argument(directory, "cues", cue_mix(&timing))?;
        self.run(
            command
                .args(&graph)
                .args(["-map", "0:v:0", "-map", "[audio]", "-c:v", "copy"])
                .args(["-c:a", "aac", "-ar", "48000", "-ac", "2", "-y"])
                .arg(output),
            "laying voice-over and sound effects",
        )
    }

    /// Sums `cues` into one track of `kind`, `seconds` long, in batches of `CUE_BATCH`, and returns
    /// its file.
    fn premix(
        &self,
        mut cues: Vec<(f64, CueSound, PathBuf)>,
        kind: CueSound,
        seconds: f64,
        directory: &Path,
        name: &str,
    ) -> Result<PathBuf, Box<dyn Error>> {
        let mut round = 0;
        loop {
            let mut made = Vec::new();
            for (number, batch) in cues.chunks(CUE_BATCH).enumerate() {
                let track = directory.join(format!("{name}-{round}-{number}.wav"));
                let mut command = crate::quiet_command(crate::media_tools::ffmpeg());
                command
                    .args(["-nostdin", "-v", "error", "-f", "lavfi", "-t"])
                    .arg(format!("{seconds:.3}"))
                    .args(["-i", "anullsrc=r=48000:cl=stereo"]);
                for (_, _, path) in batch {
                    command.arg("-i").arg(path);
                }
                let timing: Vec<(f64, CueSound)> =
                    batch.iter().map(|(at, sound, _)| (*at, *sound)).collect();
                let graph = crate::motion_spec::graph_argument(
                    directory,
                    &format!("{name}-{round}-{number}"),
                    premix_graph(&timing),
                )?;
                self.run(
                    command
                        .args(&graph)
                        .args([
                            "-map",
                            "[audio]",
                            "-c:a",
                            "pcm_s16le",
                            "-ar",
                            "48000",
                            "-ac",
                            "2",
                            "-y",
                        ])
                        .arg(&track),
                    "premixing voice-over and sound effects",
                )?;
                made.push((0.0, kind, track));
            }
            // Earlier rounds' premixes are summed now; the cues' own files stay.
            if round > 0 {
                for (_, _, path) in &cues {
                    let _ = fs::remove_file(path);
                }
            }
            if made.len() == 1 {
                return Ok(made.remove(0).2);
            }
            cues = made;
            round += 1;
        }
    }

    /// Loops `music` under the mastered speech at a background level, lowered about 10 dB while
    /// anyone speaks and faded out over the last 1.5 seconds, then limited to the delivery peak.
    fn lay_music(&self, input: &Path, music: &Path, output: &Path) -> Result<(), Box<dyn Error>> {
        self.lay_music_tracks(input, &[(music, 0.0)], false, output)
    }

    /// Like `lay_music`, changing to each further track at its start time (in seconds) with a
    /// crossfade. Each track is levelled on its own so the changes keep one loudness.
    fn trim_silence(&self, track: &Path, output: &Path) -> Result<(), Box<dyn Error>> {
        self.run(
            crate::quiet_command(crate::media_tools::ffmpeg())
                .args([
                    "-nostdin",
                    "-v",
                    "error",
                    "-protocol_whitelist",
                    "file",
                    "-i",
                ])
                .arg(track)
                .args(["-map", "0:a:0", "-af"])
                .arg(TRIM_SILENCE)
                .args(["-c:a", "pcm_s16le", "-y"])
                .arg(output),
            "trimming silence from a music track",
        )
    }

    fn lay_music_tracks(
        &self,
        input: &Path,
        tracks: &[(&Path, f64)],
        featured: bool,
        output: &Path,
    ) -> Result<(), Box<dyn Error>> {
        let length = probe_duration(input)?;
        let fade_at = (length - 1.5).max(0.0);
        let stereo = "aformat=sample_rates=48000:channel_layouts=stereo";
        let mut command = crate::quiet_command(crate::media_tools::ffmpeg());
        command
            .args([
                "-nostdin",
                "-v",
                "error",
                "-protocol_whitelist",
                "file",
                "-i",
            ])
            .arg(input);
        // Generated tracks often end in silence, which would leave gaps where they loop or hand over.
        let trimmed = tempfile::tempdir()?;
        for (index, (track, _)) in tracks.iter().enumerate() {
            let sound = trimmed.path().join(format!("{index}.wav"));
            self.trim_silence(track, &sound)?;
            command.args(["-stream_loop", "-1", "-i"]).arg(sound);
        }
        let bed = music_bed(
            tracks.iter().map(|(_, start)| *start).collect(),
            length,
            stereo,
            featured,
        );
        // Featured music sits nearer the voice's level and gives way further while anyone speaks.
        // A soft knee, a slow attack and a release longer than the pauses between lines keep the
        // bed steady through a voice-over instead of pumping back up in every gap.
        let duck = if featured {
            "threshold=0.03:ratio=3:attack=150:release=1500:knee=6"
        } else {
            "threshold=0.03:ratio=4:attack=150:release=1500:knee=6"
        };
        self.run(
            command
                .arg("-filter_complex")
                .arg(format!(
                    "{bed}\
                     [0:a:0]{stereo},asplit=2[speech][key];\
                     [bed][key]sidechaincompress={duck}[ducked];\
                     [speech][ducked]amix=inputs=2:normalize=0:duration=first,\
                     afade=t=out:st={fade_at:.3}:d=1.5,alimiter=limit=0.84:level=false,aresample=48000[audio]"
                ))
                .args(["-map", "0:v:0", "-map", "[audio]", "-c:v", "copy"])
                .args(["-c:a", "aac", "-ar", "48000", "-ac", "2"])
                .args(["-movflags", "+faststart", "-y"])
                .arg(output),
            "laying the music under the video",
        )
    }

    /// Compares the finished video's duration with the parts it was joined from.
    fn check_render(
        &self,
        video: &Path,
        parts: &[f64],
        kinds: &[PartKind],
    ) -> Result<RenderCheck, Box<dyn Error>> {
        let seconds = probe_duration(video)?;
        let expected_seconds = parts.iter().sum();
        if !duration_matches(seconds, parts) {
            return Err(io::Error::other(format!(
                "The rendered video lasts {seconds:.2} s, but its parts add up to {expected_seconds:.2} s"
            ))
            .into());
        }
        let joins = parts
            .iter()
            .scan(0.0, |at, part| {
                *at += part;
                Some(*at)
            })
            .take(parts.len().saturating_sub(1))
            .collect();
        let mut at = 0.0;
        let parts = kinds
            .iter()
            .zip(parts)
            .map(|(&kind, &length)| {
                let start = at;
                at += length;
                RenderedPart {
                    kind,
                    start,
                    end: at,
                }
            })
            .collect();
        Ok(RenderCheck {
            seconds,
            expected_seconds,
            joins,
            parts,
            transitions: Vec::new(),
            sound_shifts: Vec::new(),
        })
    }
}

/// Runs FFmpeg until it ends or `check` fails, returning what it wrote to stderr.
fn run_command(
    command: &mut Command,
    operation: &str,
    check: crate::parallel_render::Check<'_>,
) -> Result<String, Box<dyn Error>> {
    let mut process = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .launch()?;
    // FFmpeg runs with `-v error`, so its error output stays small.
    let errors = process.stderr.take().map(|mut stderr| {
        thread::spawn(move || {
            let mut text = String::new();
            let _ = std::io::Read::read_to_string(&mut stderr, &mut text);
            text
        })
    });
    loop {
        if let Some(status) = process.try_wait()? {
            let errors = errors
                .and_then(|reader| reader.join().ok())
                .unwrap_or_default();
            return if status.success() {
                Ok(errors)
            } else {
                Err(crate::render_memory::ffmpeg_error(
                    status,
                    &format!("FFmpeg failed while {operation} ({status})"),
                    &errors,
                    command.get_args(),
                ))
            };
        }
        if let Err(error) = check() {
            let _ = process.kill();
            let _ = process.wait();
            return Err(error);
        }
        thread::sleep(Duration::from_millis(250));
    }
}

fn probe_duration(path: &Path) -> Result<f64, Box<dyn Error>> {
    let output = crate::quiet_command(crate::media_tools::ffprobe())
        .args(["-v", "error", "-protocol_whitelist", "file"])
        .args(["-show_entries", "format=duration", "-of", "csv=p=0"])
        .arg(path)
        .launch_output()
        .map_err(|error| {
            io::Error::new(error.kind(), format!("ffprobe could not start: {error}"))
        })?;
    String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|seconds| output.status.success() && seconds.is_finite())
        .ok_or_else(|| {
            let errors = String::from_utf8_lossy(&output.stderr);
            io::Error::other(format!(
                "Could not measure a rendered video's duration ({}): {}",
                output.status,
                errors.lines().rev().take(4).collect::<Vec<_>>().join(" | ")
            ))
            .into()
        })
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_cut_may_end_one_frame_past_the_picture() {
        use super::{PreviewCut, cut_end_within};
        let cut = |start_ms, end_ms| PreviewCut {
            asset_id: 1,
            start_ms,
            end_ms,
            grade: None,
            framing: None,
        };
        let rate = Some("30000/1001");
        assert_eq!(cut_end_within(&cut(0, 4000), 4.0, rate), Some(4000));
        assert_eq!(cut_end_within(&cut(0, 4033), 4.0, rate), Some(4000));
        assert_eq!(cut_end_within(&cut(0, 4100), 4.0, rate), None);
        assert_eq!(cut_end_within(&cut(4000, 4020), 4.0, rate), None);
        assert_eq!(cut_end_within(&cut(0, 4041), 4.0, None), Some(4000));
    }

    /// Whether FFmpeg cannot run here, as on CI runners without it; a render check then skips.
    fn without_ffmpeg(check: &str) -> bool {
        let missing = crate::quiet_command(crate::media_tools::ffmpeg())
            .arg("-version")
            .output()
            .is_err();
        if missing {
            eprintln!("FFmpeg is unavailable; skipping the {check} check");
        }
        missing
    }

    #[test]
    fn music_loses_the_silence_at_both_ends() {
        if crate::quiet_command(crate::media_tools::ffmpeg())
            .arg("-version")
            .output()
            .is_err()
        {
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let output = directory.path().join("trimmed.wav");
        let made = crate::quiet_command(crate::media_tools::ffmpeg())
            .args(["-nostdin", "-v", "error", "-f", "lavfi", "-i"])
            .arg("anullsrc=r=48000:cl=stereo:d=1[a];sine=f=440:d=2,aformat=channel_layouts=stereo[b];anullsrc=r=48000:cl=stereo:d=1.5[c];[a][b][c]concat=n=3:v=0:a=1")
            .arg("-af")
            .arg(super::TRIM_SILENCE)
            .arg(&output)
            .status()
            .unwrap();
        assert!(made.success());
        let seconds = crate::source_transcripts::media_duration(&output).unwrap();
        assert!((seconds - 2.1).abs() < 0.08, "{seconds}");
    }

    #[test]
    fn storyboard_scenes_get_their_music_with_or_without_a_voice() {
        use crate::{DraftSettings, RunOptions, WorkspaceStore};
        let dir = tempfile::tempdir().unwrap();
        let make = |path: &std::path::Path, args: &[&str]| {
            crate::quiet_command(crate::media_tools::ffmpeg())
                .args(["-nostdin", "-v", "error"])
                .args(args)
                .arg(path)
                .status()
                .is_ok_and(|status| status.success())
        };
        let scenes = [
            "-f",
            "lavfi",
            "-i",
            "color=c=gray:s=160x90:d=2",
            "-f",
            "lavfi",
            "-i",
            "sine=f=220:d=2",
            "-shortest",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-y",
        ];
        let music = dir.path().join("music.wav");
        if !make(&music, &["-f", "lavfi", "-i", "sine=f=660:d=2", "-y"]) {
            eprintln!("FFmpeg is unavailable; skipping the soundtrack check");
            return;
        }
        let database = dir.path().join("arrumo.db");
        let mut store = WorkspaceStore::open(&database).unwrap();
        let workspace = store.create("Studio").unwrap().id;
        let profile = store
            .create_profile(workspace, "Shorts", "", None)
            .unwrap()
            .id;
        let draft = store
            .create_video_draft(
                workspace,
                DraftSettings {
                    title: "Story".into(),
                    intent: "A storyboard".into(),
                    profile_id: Some(profile),
                    source_ids: vec![],
                },
            )
            .unwrap();
        let run = store
            .enqueue_video_draft(workspace, draft.id, "key", &RunOptions::default())
            .unwrap()
            .id;
        let attempt = store.claim_generation(workspace).unwrap().unwrap().attempt;
        let renderer = super::ActiveRender {
            store: &store,
            workspace_id: workspace,
            run_id: run,
            attempt,
        };
        for voiced in [false, true] {
            let joined = dir.path().join(format!("joined-{voiced}.mp4"));
            let staged = dir.path().join(format!("staged-{voiced}.mp4"));
            let finished = dir.path().join(format!("finished-{voiced}.mp4"));
            assert!(make(&joined, &scenes));
            renderer
                .add_soundtrack(&joined, &staged, &finished, &[(&music, 0.0)], false, voiced)
                .unwrap();
            assert!(finished.is_file(), "voiced: {voiced}");
            assert!(!staged.exists() && !joined.exists(), "voiced: {voiced}");
        }
    }

    /// The loudest moment of `hertz` in the 0.3 seconds of `video` from `from`, in dB.
    fn band_level(video: &std::path::Path, from: f64, hertz: u32) -> f64 {
        let band = format!("bandpass=f={hertz}:width_type=q:w=20");
        let report = crate::quiet_command(crate::media_tools::ffmpeg())
            .args([
                "-v",
                "info",
                "-ss",
                &format!("{from:.2}"),
                "-t",
                "0.3",
                "-i",
            ])
            .arg(video)
            .arg("-af")
            .arg(format!("{band},{band},volumedetect"))
            .args(["-vn", "-f", "null", "-"])
            .output()
            .unwrap();
        String::from_utf8_lossy(&report.stderr)
            .lines()
            .find_map(|line| line.split("max_volume: ").nth(1))
            .and_then(|value| value.trim_end_matches(" dB").parse::<f64>().ok())
            .unwrap_or(-91.0)
    }

    /// Makes a media file with FFmpeg, or returns false when FFmpeg is unavailable.
    fn make_media(path: &std::path::Path, args: &[&str]) -> bool {
        crate::quiet_command(crate::media_tools::ffmpeg())
            .args(["-nostdin", "-v", "error"])
            .args(args)
            .arg(path)
            .status()
            .is_ok_and(|status| status.success())
    }

    #[test]
    fn sound_shifts_carry_a_cut_over_the_join_and_levels_hold_per_cut() {
        if without_ffmpeg("sound shift") {
            return;
        }
        use serde_json::json;
        let dir = tempfile::tempdir().unwrap();
        // 400 Hz for five seconds, then 500 Hz.
        let footage = dir.path().join("tones.mp4");
        assert!(make_media(
            &footage,
            &[
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x180:rate=30:duration=10",
                "-filter_complex",
                "sine=f=400:d=5:sample_rate=48000[a];sine=f=500:d=5:sample_rate=48000[b];[a][b]concat=n=2:v=0:a=1[s]",
                "-map",
                "0:v",
                "-map",
                "[s]",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-shortest",
                "-y",
            ],
        ));
        let edit = |shift: Option<i32>, levels: [serde_json::Value; 2]| {
            move |ids: &[i64]| {
                let mut cuts = json!([
                    {"asset_id": ids[0], "start_ms": 1000, "end_ms": 3000},
                    {"asset_id": ids[0], "start_ms": 6000, "end_ms": 8000},
                ]);
                for (cut, level) in cuts.as_array_mut().unwrap().iter_mut().zip(&levels) {
                    if let Some(level) = level.as_object() {
                        cut.as_object_mut().unwrap().extend(level.clone());
                    }
                }
                let mut edit = json!({"summary": "Cut", "cuts": cuts});
                if let Some(ms) = shift {
                    edit["sound_shifts"] = json!([{"into": {"of": "cut", "index": 1}, "ms": ms}]);
                }
                edit
            }
        };
        let plain = [json!(null), json!(null)];
        let render = |name: &str, shift, levels| {
            render_footage_edit(&dir.path().join(name), &[&footage], edit(shift, levels))
        };
        let straight = render("straight", None, plain.clone());
        let late = render("l-cut", Some(300), plain.clone());
        let early = render("j-cut", Some(-300), plain.clone());
        let heard = |video: &std::path::Path, from: f64, hertz| band_level(video, from, hertz);
        // An L cut keeps the first cut's 400 Hz over 2.0–2.3 s; a straight cut does not.
        assert!(heard(&late, 2.02, 400) > heard(&straight, 2.05, 400) + 20.0);
        assert!(
            heard(&late, 2.4, 500) > heard(&late, 2.4, 400) + 20.0,
            "then the next cut"
        );
        assert!(
            heard(&late, 2.34, 400) < heard(&late, 2.02, 400) - 20.0,
            "stopping at 2.3 s"
        );
        // A J cut brings the next cut's 500 Hz in at 1.7 s.
        assert!(heard(&early, 1.72, 500) > heard(&straight, 1.65, 500) + 20.0);
        assert!(
            heard(&early, 1.3, 400) > heard(&early, 1.3, 500) + 20.0,
            "the first cut before"
        );
        let length =
            |video: &std::path::Path| crate::source_transcripts::media_duration(video).unwrap();
        if let Ok(keep) = std::env::var("SHIFT_KEEP") {
            for (name, video) in [("straight", &straight), ("late", &late), ("early", &early)] {
                std::fs::copy(
                    video,
                    std::path::Path::new(&keep).join(format!("{name}.mp4")),
                )
                .unwrap();
            }
        }
        assert!(
            (length(&late) - length(&straight)).abs() < 0.03,
            "{} {}",
            length(&late),
            length(&straight)
        );
        // A muted cut is silent and the other keeps its sound; a quieter cut drops against the
        // other by its gain.
        let muted = render("muted", None, [json!(null), json!({"muted": true})]);
        assert!(
            heard(&muted, 3.0, 500) < -80.0,
            "{}",
            heard(&muted, 3.0, 500)
        );
        assert!(heard(&muted, 1.0, 400) > -40.0);
        let quieter = render("quieter", None, [json!({"volume_db": -12}), json!(null)]);
        let gap = |video: &std::path::Path| heard(video, 3.0, 500) - heard(video, 1.0, 400);
        let dropped = gap(&quieter) - gap(&straight);
        assert!((dropped - 12.0).abs() < 1.5, "dropped {dropped} dB");
    }

    #[test]
    fn music_under_muted_cuts_is_mastered_as_the_video_sound() {
        if without_ffmpeg("muted cut") {
            return;
        }
        use serde_json::json;
        let dir = tempfile::tempdir().unwrap();
        let footage = dir.path().join("talk.mp4");
        assert!(make_media(
            &footage,
            &[
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x180:rate=30:duration=8",
                "-f",
                "lavfi",
                "-i",
                "sine=f=2000:d=8:sample_rate=48000",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-shortest",
                "-y",
            ],
        ));
        let music = dir.path().join("music.wav");
        assert!(make_media(
            &music,
            &["-f", "lavfi", "-i", "sine=f=600:d=8", "-y"]
        ));
        let preview = render_footage_edit(&dir.path().join("render"), &[&footage, &music], |ids| {
            json!({"summary": "Cut", "music": {"asset_id": ids[1]},
                   "cuts": [{"asset_id": ids[0], "start_ms": 0, "end_ms": 2500, "muted": true},
                            {"asset_id": ids[0], "start_ms": 4000, "end_ms": 6500, "muted": true}]})
        });
        let (voice, bed) = (
            band_level(&preview, 1.0, 2000),
            band_level(&preview, 1.0, 600),
        );
        assert!(
            voice < bed - 40.0,
            "the cuts are silent: {voice} dB against {bed} dB"
        );
        assert!(bed > -30.0, "the music plays");
        let report = crate::quiet_command(crate::media_tools::ffmpeg())
            .args(["-nostdin", "-v", "info", "-i"])
            .arg(&preview)
            .args(["-af", "ebur128", "-f", "null", "-"])
            .output()
            .unwrap();
        let loudness: f64 = String::from_utf8_lossy(&report.stderr)
            .rsplit("I:")
            .next()
            .and_then(|rest| rest.split_whitespace().next()?.parse().ok())
            .unwrap();
        assert!((loudness + 14.0).abs() < 1.5, "mastered to {loudness} LUFS");
    }

    #[test]
    fn placed_music_follows_its_level_and_ducking() {
        if without_ffmpeg("level") {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let speech = dir.path().join("speech.wav");
        let music = dir.path().join("music.wav");
        assert!(make_media(
            &speech,
            &[
                "-f",
                "lavfi",
                "-i",
                "sine=f=1000:d=3,apad=whole_dur=9",
                "-y"
            ]
        ));
        assert!(make_media(
            &music,
            &["-f", "lavfi", "-i", "sine=f=300:d=9", "-y"]
        ));
        let mix = |duck: bool, volume_db: f64, levels: Vec<(f64, f64)>| {
            let laid = crate::soundtrack::Laid {
                path: music.clone(),
                role: crate::soundtrack::Role::BackgroundMusic,
                start: 0.0,
                end: Some(9.0),
                fade_in: 0.0,
                fade_out: 0.0,
                volume_db,
                duck,
                levels,
            };
            let output = dir.path().join(format!("mix-{duck}-{volume_db}.wav"));
            let status = crate::quiet_command(crate::media_tools::ffmpeg())
                .args(["-nostdin", "-v", "error", "-i"])
                .arg(&speech)
                .arg("-i")
                .arg(&music)
                .arg("-filter_complex")
                .arg(crate::soundtrack::mix_graph(&[laid]))
                .args(["-map", "[audio]", "-y"])
                .arg(&output)
                .status()
                .unwrap();
            assert!(status.success());
            output
        };
        let ducked = mix(true, 0.0, vec![(5.0, 0.0), (6.0, -20.0)]);
        let steady = mix(false, 0.0, vec![(5.0, 0.0), (6.0, -20.0)]);
        let louder = mix(true, 6.0, Vec::new());
        let under = |file: &std::path::Path, at: f64| band_level(file, at, 300);
        assert!(
            under(&ducked, 2.0) < under(&ducked, 4.2) - 3.0,
            "gives way under speech"
        );
        assert!(
            (under(&steady, 2.0) - under(&steady, 4.2)).abs() < 1.5,
            "holds its level"
        );
        let dip = under(&steady, 4.2) - under(&steady, 7.5);
        assert!((dip - 20.0).abs() < 2.0, "dips 20 dB, not {dip}");
        let raised = under(&louder, 7.5) - under(&ducked, 4.2);
        assert!((raised - 6.0).abs() < 2.0, "raised 6 dB, not {raised}");
    }

    /// A footage card animation of `seconds` on `background`.
    fn card(seconds: f64, background: &str) -> serde_json::Value {
        serde_json::json!({"title": "Card", "kind": "animation", "usage": "Card",
            "durationSeconds": seconds, "background": background,
            "layers": [{"type": "box", "text": null, "assetId": null, "x": 0.5, "y": 0.5,
            "width": 0.2, "height": 0.2, "size": 0.05, "color": background, "bold": false,
            "opacity": 1, "start": 0, "end": seconds, "enter": "none", "exit": "none",
            "sound": "none", "clipStart": 0, "zoom": []}]})
    }

    /// Renders the preview of the edit `edit` makes from the imported `media` IDs (footage
    /// first), in a fresh workspace under `dir`, and returns the portrait format's preview video.
    fn render_footage_edit(
        dir: &std::path::Path,
        media: &[&std::path::Path],
        edit: impl Fn(&[i64]) -> serde_json::Value,
    ) -> std::path::PathBuf {
        let (database, store, (workspace, run, attempt), ids) = footage_run_at_preview(dir, media);
        store
            .render_preview_videos(&database, workspace, run, attempt, &edit(&ids))
            .unwrap();
        // By name: folder order differs between file systems.
        let delivery = crate::delivery_directory(&database, workspace, run);
        let video = delivery.join(format!("preview-{attempt}-2.mp4"));
        assert!(video.exists(), "{}", video.display());
        video
    }

    /// A run of `media` claimed at its preview stage: its database, store, ids and the assets.
    fn footage_run_at_preview(
        dir: &std::path::Path,
        media: &[&std::path::Path],
    ) -> (
        std::path::PathBuf,
        crate::WorkspaceStore,
        (i64, i64, i64),
        Vec<i64>,
    ) {
        use crate::{DraftSettings, RunOptions, WorkspaceStore, generation_plan::ProductionStage};
        use serde_json::json;
        std::fs::create_dir_all(dir).unwrap();
        let database = dir.join("arrumo.db");
        let mut store = WorkspaceStore::open(&database).unwrap();
        // STRESS_MEMORY and STRESS_EDGE render at a chosen level and preview size.
        if let Ok(level) = std::env::var("STRESS_MEMORY") {
            store
                .set_render_memory(Some(serde_json::from_value(json!(level)).unwrap()))
                .unwrap();
        }
        if let Some(edge) = std::env::var("STRESS_EDGE")
            .ok()
            .and_then(|edge| edge.parse().ok())
        {
            store.set_preview_max_edge(Some(edge)).unwrap();
        }
        let workspace = store.create("Studio").unwrap().id;
        let root = crate::asset_root(&database);
        let ids: Vec<i64> = media
            .iter()
            .map(|path| store.import_asset(&root, workspace, path).unwrap().id)
            .collect();
        let profile = store
            .create_profile(workspace, "Talks", "", None)
            .unwrap()
            .id;
        let draft = store
            .create_video_draft(
                workspace,
                DraftSettings {
                    title: "Talk".into(),
                    intent: "A talk".into(),
                    profile_id: Some(profile),
                    source_ids: vec![ids[0]],
                },
            )
            .unwrap();
        let options = RunOptions {
            autopilot: true,
            ..RunOptions::default()
        };
        let run = store
            .enqueue_video_draft(workspace, draft.id, "key", &options)
            .unwrap()
            .id;
        for (stage, result) in [
            (ProductionStage::Script, json!({"markdown": "## Hello"})),
            (
                ProductionStage::Assets,
                json!({"summary": "None", "asset_plan": []}),
            ),
        ] {
            let attempt = store.claim_generation(workspace).unwrap().unwrap().attempt;
            store
                .submit_production_result(workspace, run, attempt, stage, &result)
                .unwrap();
        }
        let attempt = store.claim_generation(workspace).unwrap().unwrap().attempt;
        (database, store, (workspace, run, attempt), ids)
    }

    #[test]
    fn a_draft_renders_the_whole_edit_small_and_keeps_nothing() {
        use serde_json::json;
        if without_ffmpeg("draft render") {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let footage = dir.path().join("talk.mp4");
        assert!(make_media(
            &footage,
            &[
                "-f",
                "lavfi",
                "-i",
                "testsrc2=s=1280x720:r=30:d=6",
                "-f",
                "lavfi",
                "-i",
                "sine=f=440:d=6:sample_rate=48000",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-shortest",
                "-y",
            ],
        ));
        let (database, store, scope, ids) = footage_run_at_preview(dir.path(), &[&footage]);
        let edit = json!({
            "summary": "Cut",
            "cuts": [
                {"asset_id": ids[0], "start_ms": 0, "end_ms": 2000},
                {"asset_id": ids[0], "start_ms": 3000, "end_ms": 4500},
            ],
            "animations": [], "motion_inserts": [], "motion_overlays": [],
            "video_overlays": {"progress": {"edge": "bottom", "thickness": 20}},
        });
        let count_results = || -> i64 {
            store
                .0
                .query_row(
                    "SELECT COUNT(*) FROM production_results WHERE run_id = ?1",
                    [scope.1],
                    |row| row.get(0),
                )
                .unwrap()
        };
        let before = count_results();
        let drafts = tempfile::tempdir().unwrap();
        let (video, seconds) = store
            .render_draft_edit(&database, scope, &edit, drafts.path())
            .unwrap();
        assert!((seconds - 3.5).abs() < 0.1, "{seconds}");
        let probed = std::process::Command::new(crate::media_tools::ffprobe())
            .args([
                "-v",
                "error",
                "-select_streams",
                "v:0",
                "-show_entries",
                "stream=width,height",
                "-of",
                "csv=p=0",
            ])
            .arg(&video)
            .output()
            .unwrap();
        let size: Vec<u32> = String::from_utf8_lossy(&probed.stdout)
            .trim()
            .split(',')
            .map(|side| side.parse().unwrap())
            .collect();
        assert_eq!(size.iter().max(), Some(&super::DRAFT_MAX_EDGE), "{size:?}");
        let delivery = crate::delivery_directory(&database, scope.0, scope.1);
        assert!(
            !delivery.exists() || std::fs::read_dir(&delivery).unwrap().next().is_none(),
            "a draft left files in the delivery folder"
        );
        assert_eq!(count_results(), before);
        // The real preview still renders after a draft.
        store
            .render_preview_videos(&database, scope.0, scope.1, scope.2, &edit)
            .unwrap();
        // A run that is no longer running draws no drafts.
        let other = tempfile::tempdir().unwrap();
        assert!(
            store
                .render_draft_edit(&database, scope, &edit, other.path())
                .is_err()
        );
    }

    /// The colour at the middle of `video`'s frame at `at` seconds.
    fn pixel(video: &std::path::Path, at: f64) -> Vec<u8> {
        crate::quiet_command(crate::media_tools::ffmpeg())
            .args(["-v", "error", "-ss", &format!("{at:.3}"), "-i"])
            .arg(video)
            .args([
                "-frames:v",
                "1",
                "-vf",
                "crop=8:8:(iw-8)/2:(ih-8)/2,scale=1:1",
            ])
            .args(["-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
            .output()
            .unwrap()
            .stdout
    }

    fn near(found: &[u8], want: [u8; 3]) -> bool {
        found.len() == 3
            && found
                .iter()
                .zip(want)
                .all(|(found, want)| found.abs_diff(want) < 40)
    }

    /// The colour around a point of `video`'s frame at `at` seconds, given as fractions of its
    /// width and height.
    fn pixel_at(video: &std::path::Path, at: f64, (x, y): (f64, f64)) -> Vec<u8> {
        crate::quiet_command(crate::media_tools::ffmpeg())
            .args(["-v", "error", "-ss", &format!("{at:.3}"), "-i"])
            .arg(video)
            .args([
                "-frames:v",
                "1",
                "-vf",
                &format!("crop=4:4:iw*{x}-2:ih*{y}-2,scale=1:1"),
            ])
            .args(["-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
            .output()
            .unwrap()
            .stdout
    }

    #[test]
    fn picture_effects_zoom_turn_colour_hide_and_fill_in_the_render() {
        use serde_json::json;
        if without_ffmpeg("picture effect") {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        // Upright footage like the preview: red on the left, blue on the right, and a white square
        // near the top left corner.
        let footage = dir.path().join("halves.mp4");
        assert!(make_media(
            &footage,
            &[
                "-f",
                "lavfi",
                "-i",
                "color=c=red:s=360x640:r=30:d=7",
                "-f",
                "lavfi",
                "-i",
                "color=c=blue:s=180x640:r=30:d=7",
                "-f",
                "lavfi",
                "-i",
                "color=c=white:s=40x40:r=30:d=7",
                "-f",
                "lavfi",
                "-i",
                "sine=f=440:d=7:sample_rate=48000",
                "-filter_complex",
                "[0:v][1:v]overlay=180:0[h];[h][2:v]overlay=16:32[v]",
                "-map",
                "[v]",
                "-map",
                "3:a",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-y",
            ],
        ));
        let centred = json!({"fill": true, "x": 500, "y": 500});
        let edit = |effects: bool| {
            let centred = centred.clone();
            move |ids: &[i64]| {
                let with = |value: serde_json::Value| if effects { value } else { json!(null) };
                let mut cuts = json!([
                    {"asset_id": ids[0], "start_ms": 500, "end_ms": 2000, "framing": centred,
                     "effects": with(json!({"zoom": {"from": 100, "to": 200}}))},
                    {"asset_id": ids[0], "start_ms": 3000, "end_ms": 5000, "framing": centred,
                     "effects": with(json!({"rotate": 180, "look": "mono"}))},
                    {"asset_id": ids[0], "start_ms": 5000, "end_ms": 6400, "framing": centred,
                     "effects": with(json!({"areas": [{"hide": "blur", "x": 0, "y": 0,
                         "width": 200, "height": 200, "from_ms": 5000, "to_ms": 6400}]}))},
                    {"asset_id": ids[0], "start_ms": 500, "end_ms": 2000,
                     "framing": {"fill": false, "x": 500, "y": 500},
                     "effects": with(json!({"rotate": 90, "blurred_fill": true}))},
                ]);
                for cut in cuts.as_array_mut().unwrap() {
                    if cut["effects"].is_null() {
                        cut.as_object_mut().unwrap().remove("effects");
                    }
                }
                json!({
                    "summary": "Cut", "cuts": cuts, "animations": [], "motion_inserts": [],
                    "motion_overlays": [],
                    "transitions": [{"into": {"of": "cut", "index": 1}, "kind": "fade", "ms": 400}],
                })
            }
        };
        let styled = render_footage_edit(&dir.path().join("styled"), &[&footage], edit(true));
        let plain = render_footage_edit(&dir.path().join("plain"), &[&footage], edit(false));
        // EFFECTS_KEEP copies both renders into a folder, to look at them.
        if let Ok(keep) = std::env::var("EFFECTS_KEEP") {
            std::fs::copy(&styled, format!("{keep}/styled.mp4")).unwrap();
            std::fs::copy(&plain, format!("{keep}/plain.mp4")).unwrap();
        }
        let corner = (0.1, 0.08);
        let is_white = |found: &[u8]| near(found, [255, 255, 255]);
        // The first cut zooms in on the centre over its length, so the square leaves the frame.
        assert!(
            is_white(&pixel_at(&styled, 0.1, corner)),
            "{:?}",
            pixel_at(&styled, 0.1, corner)
        );
        assert!(
            near(&pixel_at(&styled, 1.2, corner), [255, 0, 0]),
            "{:?}",
            pixel_at(&styled, 1.2, corner)
        );
        assert!(is_white(&pixel_at(&plain, 1.2, corner)));
        // The second is turned upside down and grey: blue lands top left, the square bottom right.
        let grey = pixel_at(&styled, 2.5, corner);
        let spread = grey.iter().max().unwrap() - grey.iter().min().unwrap();
        assert!(spread < 16 && grey[0] < 100, "{grey:?}");
        assert!(is_white(&pixel_at(&styled, 2.5, (0.9, 0.92))));
        // The dissolve into it shows its turned, grey frames too, not the source's white square.
        let blend = pixel_at(&styled, 1.4, corner);
        assert!(blend[1] < 70 && blend[0] < 230, "{blend:?}");
        // The third blurs the square away and leaves the rest of the picture alone.
        let hidden = pixel_at(&styled, 4.2, corner);
        assert!(!is_white(&hidden) && hidden[0] > 150, "{hidden:?}");
        assert!(is_white(&pixel_at(&plain, 4.2, corner)));
        assert_eq!(
            pixel_at(&styled, 4.2, (0.75, 0.5)),
            pixel_at(&plain, 4.2, (0.75, 0.5))
        );
        // The fourth lies on its side inside the frame, over a blurred copy instead of black.
        let edge = pixel_at(&styled, 5.6, (0.5, 0.03));
        assert!(
            edge.iter().map(|value| u32::from(*value)).sum::<u32>() > 90,
            "{edge:?}"
        );
        // Every cut keeps its length, and the sound is untouched.
        let length =
            |video: &std::path::Path| crate::source_transcripts::media_duration(video).unwrap();
        assert!((length(&styled) - length(&plain)).abs() < 0.05);
        let sound = |video: &std::path::Path| {
            crate::quiet_command(crate::media_tools::ffmpeg())
                .args(["-v", "error", "-i"])
                .arg(video)
                .args(["-map", "0:a", "-f", "streamhash", "-hash", "md5", "-"])
                .output()
                .unwrap()
                .stdout
        };
        assert_eq!(sound(&styled), sound(&plain));
    }

    #[test]
    fn retimed_cuts_play_slow_frozen_backwards_and_keep_their_sound_in_step() {
        use serde_json::json;
        if without_ffmpeg("timing") {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        // Brightness tells the source moment: 20 levels a second, from black. A steady tone plays.
        let footage = dir.path().join("clock.mp4");
        assert!(make_media(
            &footage,
            &[
                "-f",
                "lavfi",
                "-i",
                "color=c=black:s=360x640:r=30:d=10",
                "-f",
                "lavfi",
                "-i",
                "sine=f=440:d=10:sample_rate=48000",
                "-vf",
                "geq=lum='16+20*T':cb=128:cr=128",
                "-c:v",
                "libx264",
                "-crf",
                "1",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-y",
            ],
        ));
        let edit = |ids: &[i64]| {
            json!({
                "summary": "Cut",
                "cuts": [
                    {"asset_id": ids[0], "start_ms": 1000, "end_ms": 5000,
                     "timing": {"speeds": [{"from_ms": 2000, "percent": 50}],
                                "freezes": [{"at_ms": 4000, "hold_ms": 1000}]}},
                    {"asset_id": ids[0], "start_ms": 6000, "end_ms": 8000,
                     "timing": {"reverse": true}},
                    {"asset_id": ids[0], "start_ms": 8000, "end_ms": 9000,
                     "timing": {"speeds": [{"from_ms": 8000, "percent": 25}]}},
                ],
                "animations": [], "motion_inserts": [], "motion_overlays": [],
                "transitions": [{"into": {"of": "cut", "index": 1}, "kind": "fade", "ms": 300}],
            })
        };
        let video = render_footage_edit(&dir.path().join("timed"), &[&footage], edit);
        // 1 s as recorded, 2 s of source at half speed, a 1 s hold, 1 s more at half speed; 2 s
        // backwards; 1 s at a quarter speed.
        let length = crate::source_transcripts::media_duration(&video).unwrap();
        assert!((length - 14.0).abs() < 0.1, "{length}");
        let moment = |at: f64| {
            let found = pixel(&video, at);
            f64::from(found[0]) * 219.0 / 255.0 / 20.0
        };
        for (at, source) in [
            (0.5, 1.5),
            (3.0, 3.0),
            (5.5, 4.0),
            (5.9, 4.0),
            (7.0, 4.5),
            (8.8, 7.2),
            (9.5, 6.5),
            (12.0, 8.5),
        ] {
            assert!(
                (moment(at) - source).abs() < 0.15,
                "at {at} s the source should be at {source} s, found {}",
                moment(at)
            );
        }
        // The tone keeps its pitch at half speed and is silent while frozen, backwards and at
        // a quarter speed.
        let loud = band_level(&video, 0.4, 440);
        assert!(loud > -20.0, "{loud}");
        assert!((band_level(&video, 3.0, 440) - loud).abs() < 3.0);
        assert!(band_level(&video, 3.0, 220) < loud - 20.0);
        for at in [5.4, 9.0, 12.0] {
            assert!(
                band_level(&video, at, 440) < loud - 30.0,
                "silent at {at} s"
            );
        }
    }

    #[test]
    fn custom_effects_change_their_cut_and_nothing_else() {
        use serde_json::json;
        if without_ffmpeg("custom effect") {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let footage = dir.path().join("red.mp4");
        assert!(make_media(
            &footage,
            &[
                "-f",
                "lavfi",
                "-i",
                "color=c=red:s=360x640:r=30:d=7",
                "-f",
                "lavfi",
                "-i",
                "sine=f=440:d=7:sample_rate=48000",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-shortest",
                "-y",
            ],
        ));
        let custom = |filter: &str, options: serde_json::Value| json!({"steps": [{"filter": filter, "options": options}], "purpose": "test"});
        let edit = |ids: &[i64]| {
            json!({
                "summary": "Cut",
                "cuts": [
                    {"asset_id": ids[0], "start_ms": 500, "end_ms": 2500,
                     "custom_effect": custom("hue", json!([["s", "0"]]))},
                    {"asset_id": ids[0], "start_ms": 3000, "end_ms": 5000,
                     "custom_effect": custom("geq", json!([
                        ["r", "if(gt(X,W/2),0,r(X,Y))"], ["g", "g(X,Y)"], ["b", "b(X,Y)"]]))},
                    {"asset_id": ids[0], "start_ms": 5500, "end_ms": 6500},
                ],
                "animations": [], "motion_inserts": [], "motion_overlays": [],
            })
        };
        let video = render_footage_edit(&dir.path().join("custom"), &[&footage], edit);
        let length = crate::source_transcripts::media_duration(&video).unwrap();
        assert!((length - 5.0).abs() < 0.1, "{length}");
        let grey = pixel_at(&video, 1.0, (0.5, 0.5));
        assert!(
            grey.iter().max().unwrap() - grey.iter().min().unwrap() < 20,
            "{grey:?}"
        );
        // The expression's commas stay inside it: the right half loses its red.
        assert!(near(&pixel_at(&video, 3.0, (0.25, 0.5)), [255, 0, 0]));
        assert!(near(&pixel_at(&video, 3.0, (0.75, 0.5)), [0, 0, 0]));
        assert!(near(&pixel_at(&video, 4.5, (0.5, 0.5)), [255, 0, 0]));
    }

    #[test]
    fn a_cut_a_frame_past_the_picture_renders_with_its_own_effect() {
        use serde_json::json;
        if without_ffmpeg("cut past the picture") {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let footage = dir.path().join("red.mp4");
        // The sound runs a second past the picture, as in recordings that stop the camera first.
        assert!(make_media(
            &footage,
            &[
                "-f",
                "lavfi",
                "-i",
                "color=c=red:s=360x640:r=30:d=3",
                "-f",
                "lavfi",
                "-i",
                "sine=f=440:d=4:sample_rate=48000",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-y",
            ],
        ));
        let edit = |ids: &[i64]| {
            json!({
                "summary": "Cut",
                "cuts": [{"asset_id": ids[0], "start_ms": 0, "end_ms": 3020,
                    "custom_effect": {"steps": [{"filter": "hue", "options": [["s", "0"]]}],
                                      "purpose": "test"}}],
                "animations": [], "motion_inserts": [], "motion_overlays": [],
            })
        };
        let video = render_footage_edit(&dir.path().join("past"), &[&footage], edit);
        let length = crate::source_transcripts::media_duration(&video).unwrap();
        assert!((length - 3.0).abs() < 0.1, "{length}");
        let grey = pixel_at(&video, 1.5, (0.5, 0.5));
        assert!(
            grey.iter().max().unwrap() - grey.iter().min().unwrap() < 20,
            "{grey:?}"
        );
    }

    #[test]
    fn the_logo_stays_on_where_the_parts_differ_in_colour_tags() {
        use serde_json::json;
        if without_ffmpeg("logo over joined parts") {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        // Footage tagged BT.709, as phones record it; the animation before it carries no tags.
        let footage = dir.path().join("tagged.mp4");
        assert!(make_media(
            &footage,
            &[
                "-f",
                "lavfi",
                "-i",
                "color=c=blue:s=640x360:r=30:d=6",
                "-f",
                "lavfi",
                "-i",
                "sine=f=440:d=6:sample_rate=48000",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-colorspace",
                "bt709",
                "-color_primaries",
                "bt709",
                "-color_trc",
                "bt709",
                "-color_range",
                "tv",
                "-c:a",
                "aac",
                "-y",
            ],
        ));
        let logo = dir.path().join("logo.png");
        assert!(make_media(
            &logo,
            &[
                "-f",
                "lavfi",
                "-i",
                "color=c=magenta:s=400x300",
                "-frames:v",
                "1",
                "-y"
            ],
        ));
        let edit = |ids: &[i64]| {
            json!({
                "summary": "Cut",
                "cuts": [{"asset_id": ids[0], "start_ms": 0, "end_ms": 4000}],
                "animations": [card(2.0, "#FFFF00")],
                "motion_inserts": [{"before_cut": 0, "animation": 0}],
                "motion_overlays": [],
                "video_overlays": {
                    "logo": {"asset_id": ids[1], "spot": "bottom_right", "size": 200,
                             "opacity": 100, "over_inserts": true},
                },
            })
        };
        let video = render_footage_edit(&dir.path().join("joined"), &[&footage, &logo], edit);
        // The logo's colour at its spot in every frame, where the parts join and after.
        let spots = crate::quiet_command(crate::media_tools::ffmpeg())
            .args(["-v", "error", "-i"])
            .arg(&video)
            .args(["-vf", "crop=8:8:iw*0.861-4:ih*0.936-4,scale=1:1"])
            .args(["-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
            .output()
            .unwrap()
            .stdout;
        let frames: Vec<&[u8]> = spots.chunks(3).collect();
        assert!(frames.len() > 150, "{}", frames.len());
        let missing: Vec<usize> = frames
            .iter()
            .enumerate()
            .filter(|(_, pixel)| !near(pixel, [255, 0, 255]))
            .map(|(frame, _)| frame)
            .collect();
        assert!(
            missing.is_empty(),
            "the logo is missing in frames {missing:?}"
        );
    }

    #[test]
    fn an_animation_over_a_join_shows_both_shots_around_it() {
        use serde_json::json;
        if without_ffmpeg("animation over a join") {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        // Red for four seconds, then blue.
        let footage = dir.path().join("shots.mp4");
        assert!(make_media(
            &footage,
            &[
                "-f",
                "lavfi",
                "-i",
                "color=c=red:s=360x640:r=30:d=4",
                "-f",
                "lavfi",
                "-i",
                "color=c=blue:s=360x640:r=30:d=4",
                "-f",
                "lavfi",
                "-i",
                "sine=f=440:d=8:sample_rate=48000",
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
        ));
        // A white bar across the middle for a second, on a green background that must not show.
        let wipe = json!({"title": "Wipe", "kind": "transition", "usage": "Between shots",
            "durationSeconds": 1, "background": "#00FF00",
            "layers": [{"type": "box", "text": null, "assetId": null, "x": 0.5, "y": 0.5,
            "width": 1, "height": 0.2, "size": 0.05, "color": "#FFFFFF", "bold": false,
            "opacity": 1, "start": 0, "end": 1, "enter": "none", "exit": "none",
            "sound": "none", "clipStart": 0, "zoom": []}]});
        let video = render_footage_edit(&dir.path().join("joined"), &[&footage], |ids| {
            json!({
                "summary": "Cut",
                "cuts": [{"asset_id": ids[0], "start_ms": 0, "end_ms": 3000},
                         {"asset_id": ids[0], "start_ms": 5000, "end_ms": 8000}],
                "animations": [wipe.clone()], "motion_inserts": [], "motion_overlays": [],
                // Centred on the join at 3 s, over a straight cut.
                "transitions": [{"into": {"of": "cut", "index": 1}, "kind": "none", "ms": null,
                                 "animation": 0}],
            })
        });
        assert!(
            (super::probe_duration(&video).unwrap() - 6.0).abs() < 0.1,
            "the video keeps its length"
        );
        let (middle, edge) = ((0.5, 0.5), (0.5, 0.1));
        for (at, point, want, what) in [
            (
                2.0,
                middle,
                [255, 0, 0],
                "the first shot before the animation",
            ),
            (2.7, middle, [255, 255, 255], "the bar over the first shot"),
            (2.7, edge, [255, 0, 0], "the first shot around the bar"),
            (3.3, middle, [255, 255, 255], "the bar over the second shot"),
            (3.3, edge, [0, 0, 255], "the second shot around the bar"),
            (
                4.0,
                middle,
                [0, 0, 255],
                "the second shot after the animation",
            ),
        ] {
            let found = pixel_at(&video, at, point);
            assert!(near(&found, want), "{what} at {at} s: {found:?}");
        }
        // Over a dissolve, starting a little before the join, under a video-wide progress bar.
        let video = render_footage_edit(&dir.path().join("faded"), &[&footage], |ids| {
            json!({
                "summary": "Cut",
                "cuts": [{"asset_id": ids[0], "start_ms": 0, "end_ms": 3000},
                         {"asset_id": ids[0], "start_ms": 5000, "end_ms": 8000}],
                "animations": [wipe.clone()], "motion_inserts": [], "motion_overlays": [],
                "transitions": [{"into": {"of": "cut", "index": 1}, "kind": "fade", "ms": null,
                                 "animation": 0, "start_ms": -200}],
                "video_overlays": {"progress": {"edge": "bottom", "thickness": 20}},
            })
        });
        assert!((super::probe_duration(&video).unwrap() - 6.0).abs() < 0.1);
        assert!(
            near(&pixel_at(&video, 3.6, middle), [255, 255, 255]),
            "the bar over the dissolve"
        );
        assert!(
            near(&pixel_at(&video, 3.9, middle), [0, 0, 255]),
            "the bar ends 0.8 s after the join"
        );
        assert!(near(&pixel_at(&video, 1.0, edge), [255, 0, 0]));
    }

    #[test]
    fn video_overlays_keep_a_logo_run_a_progress_bar_and_count_down() {
        use serde_json::json;
        if without_ffmpeg("video overlay") {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let footage = dir.path().join("halves.mp4");
        assert!(make_media(
            &footage,
            &[
                "-f",
                "lavfi",
                "-i",
                "color=c=red:s=360x640:r=30:d=7",
                "-f",
                "lavfi",
                "-i",
                "color=c=blue:s=180x640:r=30:d=7",
                "-f",
                "lavfi",
                "-i",
                "sine=f=440:d=7:sample_rate=48000",
                "-filter_complex",
                "[0:v][1:v]overlay=180:0[v]",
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
        ));
        let logo = dir.path().join("logo.png");
        assert!(make_media(
            &logo,
            &[
                "-f",
                "lavfi",
                "-i",
                "color=c=magenta:s=400x300",
                "-frames:v",
                "1",
                "-y"
            ],
        ));
        let edit = |ids: &[i64]| {
            json!({
                "summary": "Cut",
                "cuts": [
                    {"asset_id": ids[0], "start_ms": 500, "end_ms": 4500,
                     "framing": {"fill": true, "x": 500, "y": 500}},
                    {"asset_id": ids[0], "start_ms": 4500, "end_ms": 6500,
                     "framing": {"fill": true, "x": 500, "y": 500}},
                ],
                "animations": [], "motion_inserts": [], "motion_overlays": [],
                "video_overlays": {
                    "logo": {"asset_id": ids[1], "spot": "bottom_right", "size": 200,
                             "opacity": 100,
                             "from": {"of": "cut", "index": 1, "edge": "start"}},
                    "progress": {"edge": "bottom", "color": "#00FF00", "thickness": 20},
                    "countdowns": [{"at": {"of": "cut", "index": 1, "edge": "start",
                                           "offset_ms": -2000},
                                    "seconds": 2, "spot": "centre", "size": 300}],
                },
            })
        };
        let video = render_footage_edit(&dir.path().join("overlaid"), &[&footage, &logo], edit);
        let length = crate::source_transcripts::media_duration(&video).unwrap();
        assert!((length - 6.0).abs() < 0.1, "{length}");
        // The sound is kept.
        let streams = crate::quiet_command(crate::media_tools::ffprobe())
            .args([
                "-v",
                "error",
                "-show_entries",
                "stream=codec_type",
                "-of",
                "csv=p=0",
            ])
            .arg(&video)
            .output()
            .unwrap();
        assert!(String::from_utf8_lossy(&streams.stdout).contains("audio"));
        // The logo, 80 by 60 pixels 16 from the corner, appears with the second cut.
        assert!(near(&pixel_at(&video, 2.0, (0.861, 0.936)), [0, 0, 255]));
        let shown = pixel_at(&video, 5.0, (0.861, 0.936));
        assert!(near(&shown, [255, 0, 255]), "{shown:?}");
        // The bar fills along the bottom as the video plays.
        let bar = |at: f64, x: f64| pixel_at(&video, at, (x, 0.995));
        assert!(near(&bar(1.0, 0.05), [0, 255, 0]), "{:?}", bar(1.0, 0.05));
        assert!(near(&bar(1.0, 0.3), [255, 0, 0]), "{:?}", bar(1.0, 0.3));
        assert!(near(&bar(5.5, 0.85), [0, 255, 0]), "{:?}", bar(5.5, 0.85));
        // The countdown draws in the middle only in the two seconds before the second cut.
        let middle = |at: f64| -> Vec<u8> {
            crate::quiet_command(crate::media_tools::ffmpeg())
                .args(["-v", "error", "-ss", &format!("{at:.3}"), "-i"])
                .arg(&video)
                .args([
                    "-frames:v",
                    "1",
                    "-vf",
                    "crop=iw*0.4:ih*0.2:iw*0.3:ih*0.4,scale=1:1",
                ])
                .args(["-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
                .output()
                .unwrap()
                .stdout
        };
        let plain = middle(1.0);
        let counting = middle(3.0);
        let after = middle(4.5);
        let distance = |a: &[u8], b: &[u8]| {
            a.iter()
                .zip(b)
                .map(|(a, b)| (i32::from(*a) - i32::from(*b)).abs())
                .sum::<i32>()
        };
        assert!(distance(&plain, &counting) > 30, "{plain:?} {counting:?}");
        assert!(distance(&plain, &after) < 15, "{plain:?} {after:?}");
    }

    #[test]
    fn layers_key_split_and_blend_over_a_cut() {
        use serde_json::json;
        if without_ffmpeg("layer") {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let footage = dir.path().join("halves.mp4");
        assert!(make_media(
            &footage,
            &[
                "-f",
                "lavfi",
                "-i",
                "color=c=red:s=360x640:r=30:d=7",
                "-f",
                "lavfi",
                "-i",
                "color=c=blue:s=180x640:r=30:d=7",
                "-f",
                "lavfi",
                "-i",
                "sine=f=440:d=7:sample_rate=48000",
                "-filter_complex",
                "[0:v][1:v]overlay=180:0[v]",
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
        ));
        // A yellow square in front of a green screen, and a magenta still.
        let screen = dir.path().join("screen.mp4");
        assert!(make_media(
            &screen,
            &[
                "-f",
                "lavfi",
                "-i",
                "color=c=0x1E9650:s=320x320:r=30:d=6",
                "-f",
                "lavfi",
                "-i",
                "color=c=yellow:s=120x120:r=30:d=6",
                "-filter_complex",
                "[0:v][1:v]overlay=100:100[v]",
                "-map",
                "[v]",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-y",
            ],
        ));
        let still = dir.path().join("still.png");
        assert!(make_media(
            &still,
            &[
                "-f",
                "lavfi",
                "-i",
                "color=c=magenta:s=400x300",
                "-frames:v",
                "1",
                "-y"
            ],
        ));
        let edit = |ids: &[i64]| {
            json!({
                "summary": "Cut",
                "cuts": [
                    {"asset_id": ids[0], "start_ms": 500, "end_ms": 4500,
                     "framing": {"fill": true, "x": 500, "y": 500},
                     "layers": [
                        {"kind": "clip", "asset_id": ids[1], "from_ms": 500, "to_ms": 3500,
                         "place": "box", "x": 550, "y": 50, "width": 400, "height": 225,
                         "key": "green"},
                        {"kind": "image", "asset_id": ids[2], "from_ms": 2000, "to_ms": 3000,
                         "place": "left"},
                     ]},
                    {"asset_id": ids[0], "start_ms": 4500, "end_ms": 6500,
                     "framing": {"fill": true, "x": 500, "y": 500},
                     "layers": [{"kind": "image", "asset_id": ids[2], "from_ms": 0,
                         "to_ms": 2000, "place": "full", "opacity": 50, "blend": "screen"}]},
                ],
                "animations": [], "motion_inserts": [], "motion_overlays": [],
            })
        };
        let video = render_footage_edit(
            &dir.path().join("layered"),
            &[&footage, &screen, &still],
            edit,
        );
        let length = crate::source_transcripts::media_duration(&video).unwrap();
        assert!((length - 6.0).abs() < 0.1, "{length}");
        // The keyed square sits in its box over the blue half, with no green left around it.
        let square = pixel_at(&video, 1.0, (0.75, 0.1625));
        assert!(near(&square, [255, 255, 0]), "{square:?}");
        let around = pixel_at(&video, 1.0, (0.58, 0.07));
        assert!(near(&around, [0, 0, 255]), "{around:?}");
        assert!(
            near(&pixel_at(&video, 0.3, (0.75, 0.1625)), [0, 0, 255]),
            "not yet shown"
        );
        // The split puts the still on the left and the cut, centred, on the right.
        assert!(near(&pixel_at(&video, 2.5, (0.25, 0.6)), [255, 0, 255]));
        assert!(near(&pixel_at(&video, 2.5, (0.6, 0.6)), [255, 0, 0]));
        assert!(near(&pixel_at(&video, 2.5, (0.9, 0.6)), [0, 0, 255]));
        assert!(
            near(&pixel_at(&video, 3.2, (0.25, 0.6)), [255, 0, 0]),
            "the split ends"
        );
        // The still is screened over the second cut at half strength.
        let red = pixel_at(&video, 5.0, (0.25, 0.5));
        assert!(near(&red, [255, 0, 128]), "{red:?}");
        let blue = pixel_at(&video, 5.0, (0.75, 0.5));
        assert!(near(&blue, [128, 0, 255]), "{blue:?}");
    }

    /// The frame number each frame of `video` shows from `seconds` on, as a bar in one colour
    /// channel (0 red, 2 blue) whose height counts frames; `None` where the bar is too faint.
    fn bar_frames(
        video: &std::path::Path,
        seconds: Option<(f64, f64)>,
        channel: usize,
    ) -> Vec<Option<i64>> {
        let mut command = crate::quiet_command(crate::media_tools::ffmpeg());
        command.args(["-v", "error"]);
        if let Some((start, length)) = seconds {
            command.args(["-ss", &format!("{start:.3}"), "-t", &format!("{length:.3}")]);
        }
        let output = command
            .arg("-i")
            .arg(video)
            .args([
                "-an",
                "-vf",
                "fps=30,crop=2:ih:iw/2:0,scale=1:640",
                "-fps_mode",
                "passthrough",
            ])
            .args(["-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
            .output()
            .unwrap();
        assert!(output.status.success());
        output
            .stdout
            .chunks(640 * 3)
            .map(|column| {
                let lit: Vec<f64> = (0..640)
                    .filter(|row| column[row * 3 + channel] > 60)
                    .map(|row| row as f64)
                    .collect();
                (!lit.is_empty() && lit.len() < 20).then(|| {
                    let middle = lit.iter().sum::<f64>() / lit.len() as f64;
                    ((middle - 12.5) / 8.0).round() as i64
                })
            })
            .collect()
    }

    /// Source footage at `rate` frames a second: three seconds with a red bar, then three with a
    /// blue one, each bar one step lower every frame, so a frame says which source frame it is.
    fn counted_footage(path: &std::path::Path, rate: &str) -> bool {
        let bar = |channel: &str| {
            let lit = "255*between(Y,10+8*mod(N,75),15+8*mod(N,75))";
            let (r, b) = if channel == "r" {
                (lit, "0")
            } else {
                ("0", lit)
            };
            format!("color=c=black:s=360x640:r={rate}:d=3,format=gbrp,geq=r='{r}':g='0':b='{b}'")
        };
        let (red, blue) = (bar("r"), bar("b"));
        make_media(
            path,
            &[
                "-f",
                "lavfi",
                "-i",
                &red,
                "-f",
                "lavfi",
                "-i",
                "sine=f=400:d=3:sample_rate=48000",
                "-f",
                "lavfi",
                "-i",
                &blue,
                "-f",
                "lavfi",
                "-i",
                "sine=f=600:d=3:sample_rate=48000",
                "-filter_complex",
                "[0:v][1:a][2:v][3:a]concat=n=2:v=1:a=1[v][a]",
                "-map",
                "[v]",
                "-map",
                "[a]",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-y",
            ],
        )
    }

    /// Through a dissolve, each side of the join shows its own source frames in order, as one
    /// continuous decode of the same footage would: no frame repeated or skipped where the extra
    /// footage beside a cut meets the cut, at the frame rates cameras and phones record.
    #[test]
    fn a_dissolve_shows_each_side_s_frames_in_order_at_any_frame_rate() {
        use serde_json::json;
        if without_ffmpeg("frame continuity") {
            return;
        }
        let mut broken = Vec::new();
        for rate in ["24", "25", "30000/1001", "30", "60"] {
            let dir = tempfile::tempdir().unwrap();
            let footage = dir.path().join("counted.mp4");
            assert!(counted_footage(&footage, rate));
            // Red from 0.5 s to 2.5 s, then blue from 3.5 s, dissolving for half a second.
            let edit = |ids: &[i64]| {
                json!({
                    "summary": "Cut",
                    "cuts": [{"asset_id": ids[0], "start_ms": 500, "end_ms": 2500},
                             {"asset_id": ids[0], "start_ms": 3500, "end_ms": 5500}],
                    "animations": [], "motion_inserts": [], "motion_overlays": [],
                    "transitions": [{"into": {"of": "cut", "index": 1}, "kind": "fade", "ms": 500}],
                })
            };
            let video = render_footage_edit(&dir.path().join("joined"), &[&footage], edit);
            let frames_per_frame = {
                let (n, d) = rate.split_once('/').unwrap_or((rate, "1"));
                n.parse::<f64>().unwrap() / d.parse::<f64>().unwrap() / 30.0
            };
            for (side, channel) in [("red", 0), ("blue", 2)] {
                let frames = bar_frames(&video, None, channel);
                let shown: Vec<(usize, i64)> = frames
                    .iter()
                    .enumerate()
                    .filter_map(|(index, frame)| frame.map(|frame| (index, frame)))
                    .collect();
                assert!(shown.len() >= 60, "{rate} {side}: {frames:?}");
                // Counted on past the bar's wrap, then compared with a steady pace.
                let mut lap = 0;
                let mut last = shown[0].1;
                let drift: Vec<f64> = shown
                    .iter()
                    .map(|&(index, frame)| {
                        if frame + 37 < last {
                            lap += 75;
                        }
                        last = frame;
                        (frame + lap) as f64 - index as f64 * frames_per_frame
                    })
                    .collect();
                let spread = drift.iter().cloned().fold(f64::MIN, f64::max)
                    - drift.iter().cloned().fold(f64::MAX, f64::min);
                // At a whole ratio every frame keeps the pace; otherwise frames repeat or skip on a
                // steady pattern, which drifts by less than a frame. A slip at a join adds a frame.
                let allowed = if frames_per_frame.fract() == 0.0 {
                    0.1
                } else {
                    0.95
                };
                if spread > allowed {
                    broken.push(format!("{rate} {side}: {shown:?}"));
                }
            }
        }
        assert!(
            broken.is_empty(),
            "a frame repeated or skipped at a join: {broken:#?}"
        );
    }

    #[test]
    fn transitions_blend_source_frames_and_keep_every_part_in_place() {
        use serde_json::json;
        let dir = tempfile::tempdir().unwrap();
        // Red, a white half second, blue and green, each with its own tone.
        let footage = dir.path().join("colours.mp4");
        // TRANSITION_RATE renders from footage at another frame rate, such as 25 or 60.
        let rate = std::env::var("TRANSITION_RATE").unwrap_or_else(|_| "30".into());
        let mut args: Vec<String> = Vec::new();
        for (colour, hertz, seconds) in [
            ("red", 400, 3.0),
            ("white", 500, 0.5),
            ("blue", 600, 2.5),
            ("green", 700, 3.0),
        ] {
            args.extend(["-f", "lavfi", "-i"].map(String::from));
            args.push(format!("color=c={colour}:s=320x180:r={rate}:d={seconds}"));
            args.extend(["-f", "lavfi", "-i"].map(String::from));
            args.push(format!("sine=f={hertz}:d={seconds}:sample_rate=48000"));
        }
        args.extend(
            [
                "-filter_complex",
                "[0:v][1:a][2:v][3:a][4:v][5:a][6:v][7:a]concat=n=4:v=1:a=1[v][a]",
                "-map",
                "[v]",
                "-map",
                "[a]",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-y",
            ]
            .map(String::from),
        );
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        if !make_media(&footage, &args) {
            eprintln!("FFmpeg is unavailable; skipping the transition check");
            return;
        }
        // Red, blue and green cuts of two seconds each, then a yellow end card.
        let edit = |transitions: serde_json::Value, fades: u32| {
            move |ids: &[i64]| {
                json!({
                    "summary": "Cut",
                    "cuts": [{"asset_id": ids[0], "start_ms": 500, "end_ms": 2500},
                             {"asset_id": ids[0], "start_ms": 3500, "end_ms": 5500},
                             {"asset_id": ids[0], "start_ms": 6500, "end_ms": 8500}],
                    "animations": [card(1.5, "#FFFF00")],
                    "motion_inserts": [{"before_cut": 3, "animation": 0}],
                    "motion_overlays": [],
                    "transitions": transitions,
                    "fade_in_ms": fades,
                    "fade_out_ms": fades,
                })
            }
        };
        let joined = json!([
            {"into": {"of": "cut", "index": 1}, "kind": "fade", "ms": null},
            {"into": {"of": "cut", "index": 2}, "kind": "push", "ms": null},
            {"into": {"of": "insert", "index": 0}, "kind": "cube", "ms": null}]);
        let smooth = render_footage_edit(
            &dir.path().join("smooth"),
            &[&footage],
            edit(joined.clone(), 0),
        );
        let straight = render_footage_edit(
            &dir.path().join("straight"),
            &[&footage],
            edit(json!([]), 0),
        );
        let faded = render_footage_edit(&dir.path().join("faded"), &[&footage], edit(joined, 500));
        // A dissolve of a tenth of a second gives each cut a single frame of the other.
        let soft = json!([
            {"into": {"of": "cut", "index": 1}, "kind": "fade", "ms": 100},
            {"into": {"of": "cut", "index": 2}, "kind": "fade", "ms": 100}]);
        let soft = render_footage_edit(&dir.path().join("soft"), &[&footage], edit(soft, 0));
        // Fades alone re-render only the first cut and the end card.
        let plain_fades =
            render_footage_edit(&dir.path().join("fades"), &[&footage], edit(json!([]), 500));
        let length =
            |video: &std::path::Path| crate::source_transcripts::media_duration(video).unwrap();
        for video in [&smooth, &straight, &faded, &soft, &plain_fades] {
            assert!((length(video) - 7.5).abs() < 0.1, "{}", length(video));
        }
        // The dissolve into the blue cut blends the red cut's next frames with the white frames
        // before the blue cut, centred on the join at 2 s: only white has green in it, so green
        // shows the source's own frames rather than the blue cut's first frame held. Outside the
        // dissolve each cut is untouched.
        let blend = pixel(&smooth, 1.9);
        assert!(
            blend[0] > 150 && blend[1] > 40,
            "red and white before the join: {blend:?}"
        );
        let middle = pixel(&smooth, 2.0);
        assert!(
            middle[0] > 80 && middle[2] > 80,
            "red and blue at the join: {middle:?}"
        );
        assert!(
            near(&pixel(&smooth, 1.7), [255, 0, 0]),
            "{:?}",
            pixel(&smooth, 1.7)
        );
        assert!(
            near(&pixel(&smooth, 2.3), [0, 0, 255]),
            "{:?}",
            pixel(&smooth, 2.3)
        );
        assert!(
            near(&pixel(&straight, 2.0), [0, 0, 255]),
            "a straight cut at the join"
        );
        for at in [1.0, 3.0, 5.0, 6.8] {
            assert_eq!(
                pixel(&smooth, at),
                pixel(&straight, at),
                "the middle of each part at {at} s"
            );
        }
        // The sound keeps its straight cuts.
        let sound = |video: &std::path::Path| {
            crate::quiet_command(crate::media_tools::ffmpeg())
                .args(["-v", "error", "-i"])
                .arg(video)
                .args(["-map", "0:a", "-f", "streamhash", "-hash", "md5", "-"])
                .output()
                .unwrap()
                .stdout
        };
        assert_eq!(sound(&smooth), sound(&straight));
        assert!(near(&pixel(&plain_fades, 0.0), [0, 0, 0]));
        assert!(near(&pixel(&plain_fades, 7.45), [0, 0, 0]));
        assert!(
            near(&pixel(&plain_fades, 6.8), [255, 255, 0]),
            "the card before its fade"
        );
        for at in [1.0, 2.05, 3.0, 5.0] {
            assert_eq!(
                pixel(&plain_fades, at),
                pixel(&straight, at),
                "untouched at {at} s"
            );
        }
        // Fades open and close on black, picture and sound together.
        assert!(
            near(&pixel(&faded, 0.0), [0, 0, 0]),
            "{:?}",
            pixel(&faded, 0.0)
        );
        assert!(
            near(&pixel(&faded, 7.45), [0, 0, 0]),
            "{:?}",
            pixel(&faded, 7.45)
        );
        assert!(near(&pixel(&faded, 1.0), [255, 0, 0]));
        // The loudest moment of the first 0.3 s is 60 % of the way up a half-second fade.
        assert!(band_level(&faded, 0.0, 400) < band_level(&smooth, 0.0, 400) - 3.0);
        assert!((band_level(&faded, 1.0, 400) - band_level(&smooth, 1.0, 400)).abs() < 1.0);
    }

    /// A dissolve at every join of a long edit, to measure memory at each level and check the
    /// picture stays in step with the straight cut. STRESS_KEEP keeps both renders in a folder.
    #[test]
    #[ignore = "a stress run; run it under a memory cap"]
    fn a_dissolve_at_every_join_stays_in_step() {
        use serde_json::json;
        let dir = tempfile::tempdir().unwrap();
        // STRESS_SOURCE reuses footage made beforehand, so making it is not measured.
        let footage = std::env::var("STRESS_SOURCE")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| dir.path().join("long.mp4"));
        assert!(
            footage.is_file()
                || make_media(
                    &footage,
                    &[
                        "-f",
                        "lavfi",
                        "-i",
                        "testsrc2=size=1920x1080:rate=30:duration=70",
                        "-f",
                        "lavfi",
                        "-i",
                        "sine=f=440:d=70:sample_rate=48000",
                        "-c:v",
                        "libx264",
                        "-preset",
                        "veryfast",
                        "-pix_fmt",
                        "yuv420p",
                        "-c:a",
                        "aac",
                        "-shortest",
                        "-y",
                    ],
                )
        );
        let edit = |dissolves: bool| {
            move |ids: &[i64]| {
                let cuts: Vec<serde_json::Value> = (0..16)
                    .map(|cut| json!({"asset_id": ids[0], "start_ms": 1000 + cut * 4000, "end_ms": 3500 + cut * 4000}))
                    .collect();
                let transitions: Vec<serde_json::Value> = (1..16)
                    .filter(|_| dissolves)
                    .map(|cut| json!({"into": {"of": "cut", "index": cut}, "kind": "fade", "ms": 500}))
                    .collect();
                json!({"summary": "Cut", "cuts": cuts, "transitions": transitions})
            }
        };
        // STRESS_ONLY=smooth or straight renders one of them, to measure it alone.
        let only = std::env::var("STRESS_ONLY").unwrap_or_default();
        if !only.is_empty() {
            render_footage_edit(&dir.path().join(&only), &[&footage], edit(only == "smooth"));
            return;
        }
        let smooth = render_footage_edit(&dir.path().join("smooth"), &[&footage], edit(true));
        let straight = render_footage_edit(&dir.path().join("straight"), &[&footage], edit(false));
        let length =
            |video: &std::path::Path| crate::source_transcripts::media_duration(video).unwrap();
        assert!((length(&smooth) - length(&straight)).abs() < 0.04);
        if let Ok(keep) = std::env::var("STRESS_KEEP") {
            std::fs::create_dir_all(&keep).unwrap();
            std::fs::copy(&smooth, std::path::Path::new(&keep).join("smooth.mp4")).unwrap();
            std::fs::copy(&straight, std::path::Path::new(&keep).join("straight.mp4")).unwrap();
        }
    }

    #[test]
    fn several_pieces_of_music_play_in_one_video() {
        use serde_json::{Value, json};
        let dir = tempfile::tempdir().unwrap();
        let footage = dir.path().join("silent.mp4");
        if !make_media(
            &footage,
            &[
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x180:rate=30:duration=8",
                "-f",
                "lavfi",
                "-i",
                "anullsrc=r=48000:cl=stereo:d=8",
                "-shortest",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-y",
            ],
        ) {
            eprintln!("FFmpeg is unavailable; skipping the music check");
            return;
        }
        let tone = |name: &str, hertz: u32| {
            let path = dir.path().join(name);
            let source = format!("sine=f={hertz}:d=10");
            assert!(make_media(&path, &["-f", "lavfi", "-i", &source, "-y"]));
            path
        };
        let (first, second, bed) = (
            tone("first.wav", 600),
            tone("second.wav", 1500),
            tone("bed.wav", 900),
        );
        let preview = render_footage_edit(
            &dir.path().join("render"),
            &[&footage, &first, &second, &bed],
            |ids| {
                let part = |of: &str, index: usize, edge: &str| json!({"of": of, "index": index, "edge": edge, "offset_ms": 0});
                let music = |asset: i64, role: &str, from: Value, to: Value| {
                    json!({"asset_id": asset, "role": role, "from": from, "to": to,
                           "fade_in_ms": 0, "fade_out_ms": 0, "duck": false})
                };
                // Two cuts of three seconds: one piece under each, and a bed under both.
                json!({
                    "summary": "Cut",
                    "cuts": [{"asset_id": ids[0], "start_ms": 0, "end_ms": 3000},
                             {"asset_id": ids[0], "start_ms": 4000, "end_ms": 7000}],
                    "animations": [], "motion_inserts": [], "motion_overlays": [],
                    "soundtrack": [
                        music(ids[1], "featured_music", part("cut", 0, "start"), part("cut", 0, "end")),
                        music(ids[2], "featured_music", part("cut", 1, "start"), Value::Null),
                        music(ids[3], "background_music", part("video", 0, "start"), Value::Null),
                    ],
                })
            },
        );
        let level = |at: f64, hertz: u32| band_level(&preview, at, hertz);
        for (at, hertz, playing) in [
            (1.0, 600, true),
            (1.0, 900, true),
            (1.0, 1500, false),
            (4.5, 600, false),
            (4.5, 900, true),
            (4.5, 1500, true),
        ] {
            let found = level(at, hertz);
            assert_eq!(found > -40.0, playing, "{hertz} Hz at {at} s: {found} dB");
        }
    }

    #[test]
    fn placed_music_plays_under_the_end_card_alone() {
        use serde_json::json;
        let dir = tempfile::tempdir().unwrap();
        let make = make_media;
        let footage = dir.path().join("talk.mp4");
        if !make(
            &footage,
            &[
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x180:rate=30:duration=6",
                "-f",
                "lavfi",
                "-i",
                "anullsrc=r=48000:cl=stereo:d=6",
                "-shortest",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-y",
            ],
        ) {
            eprintln!("FFmpeg is unavailable; skipping the placed sound check");
            return;
        }
        let music = dir.path().join("music.wav");
        assert!(make(&music, &["-f", "lavfi", "-i", "sine=f=600:d=3", "-y"]));
        let whoosh = dir.path().join("whoosh.wav");
        assert!(make(
            &whoosh,
            &["-f", "lavfi", "-i", "sine=f=3300:d=0.3", "-y"]
        ));
        let preview = render_footage_edit(
            &dir.path().join("render"),
            &[&footage, &music, &whoosh],
            |ids| {
                let (footage, music, whoosh) = (ids[0], ids[1], ids[2]);
                // An intro card (0–1 s), two cuts (1–5 s) and an end card (5–7 s).
                json!({
                    "summary": "Cut",
                    "cuts": [{"asset_id": footage, "start_ms": 0, "end_ms": 2000},
                             {"asset_id": footage, "start_ms": 3000, "end_ms": 5000}],
                    "animations": [card(1.0, "#203040"), card(2.0, "#203040")],
                    "motion_inserts": [{"before_cut": 0, "animation": 0}, {"before_cut": 2, "animation": 1}],
                    "motion_overlays": [],
                    "soundtrack": [
                        {"asset_id": music, "role": "featured_music", "to": null, "fade_in_ms": 0, "fade_out_ms": 0,
                         "from": {"of": "insert", "index": 1, "edge": "start", "offset_ms": 0}},
                        {"asset_id": whoosh, "role": "effect", "to": null, "fade_in_ms": null, "fade_out_ms": null,
                         "from": {"of": "insert", "index": 0, "edge": "end", "offset_ms": -200}},
                    ],
                })
            },
        );
        let seconds = crate::source_transcripts::media_duration(&preview).unwrap();
        assert!((seconds - 7.0).abs() < 0.15, "{seconds}");
        let level = |from: f64, hertz: u32| band_level(&preview, from, hertz);
        for at in [0.2, 2.0, 4.4] {
            assert!(
                level(at, 600) < -60.0,
                "no music at {at} s: {}",
                level(at, 600)
            );
        }
        for at in [5.3, 6.2] {
            assert!(
                level(at, 600) > -40.0,
                "music under the end card at {at} s: {}",
                level(at, 600)
            );
        }
        assert!(
            level(0.8, 3300) > level(3.0, 3300) + 20.0,
            "the effect lands as the intro ends"
        );
    }

    #[test]
    fn storyboard_scenes_render_side_by_side_and_play_in_order() {
        if without_ffmpeg("storyboard") {
            return;
        }
        use super::{Dimensions, PartKind, SceneMusic};
        use crate::{
            DraftSettings, RunOptions, WorkspaceStore, motion_spec::MotionSpec,
            scene_transitions::Transition,
        };
        use serde_json::json;
        let dir = tempfile::tempdir().unwrap();
        let database = dir.path().join("arrumo.db");
        let mut store = WorkspaceStore::open(&database).unwrap();
        // STRESS_MEMORY renders at a chosen level, to compare its output with another's.
        if let Ok(level) = std::env::var("STRESS_MEMORY") {
            store
                .set_render_memory(Some(serde_json::from_value(json!(level)).unwrap()))
                .unwrap();
        }
        let workspace = store.create("Studio").unwrap().id;
        let profile = store
            .create_profile(workspace, "Shorts", "", None)
            .unwrap()
            .id;
        let draft = store
            .create_video_draft(
                workspace,
                DraftSettings {
                    title: "Story".into(),
                    intent: "A storyboard".into(),
                    profile_id: Some(profile),
                    source_ids: vec![],
                },
            )
            .unwrap();
        let run = store
            .enqueue_video_draft(workspace, draft.id, "key", &RunOptions::default())
            .unwrap()
            .id;
        let attempt = store.claim_generation(workspace).unwrap().unwrap().attempt;
        let renderer = super::ActiveRender {
            store: &store,
            workspace_id: workspace,
            run_id: run,
            attempt,
        };
        let colors = [
            "#FF0000", "#00FF00", "#0000FF", "#FFFF00", "#00FFFF", "#FF00FF",
        ];
        let scenes: Vec<MotionSpec> = colors
            .iter()
            .enumerate()
            .map(|(index, color)| {
                let mut scene = MotionSpec::from_answer(
                    &json!({"title": format!("Scene {index}"), "kind": "animation",
                        "usage": "Scene", "durationSeconds": 2, "background": color,
                        "layers": [{"type": "text", "text": format!("Scene {index}"),
                        "assetId": null, "x": 0.5, "y": 0.85, "width": 0.8, "height": 0.1,
                        "size": 0.06, "color": "#FFFFFF", "bold": true, "opacity": 1,
                        "start": 0, "end": 2, "enter": "fade", "exit": "none",
                        "sound": "none", "clipStart": 0, "zoom": []}]}),
                    |_| false,
                )
                .unwrap();
                scene.transition = if index % 2 == 0 {
                    Transition::Fade
                } else {
                    Transition::None
                };
                scene
            })
            .collect();
        let scratch = dir.path().join("scratch");
        std::fs::create_dir(&scratch).unwrap();
        let width: u32 = std::env::var("STRESS_EDGE")
            .ok()
            .and_then(|edge| edge.parse().ok())
            .unwrap_or(320);
        let format = Dimensions {
            id: 1,
            width,
            height: width * 9 / 16,
        };
        let music = SceneMusic {
            first: None,
            changes: &[],
            featured: false,
        };
        let check = renderer
            .render_scenes(
                &crate::asset_root(&database),
                &scratch,
                &scenes,
                &[],
                &format,
                music,
                &super::EditTimeline::default(),
            )
            .unwrap();
        let output = scratch.join("1.mp4");
        if let Ok(keep) = std::env::var("STRESS_KEEP") {
            std::fs::copy(&output, keep).unwrap();
        }
        let kinds: Vec<PartKind> = check.parts.iter().map(|part| part.kind).collect();
        assert_eq!(kinds, (0..6).map(PartKind::Scene).collect::<Vec<_>>());
        // Each scene's colour shows in the middle of its stretch.
        for (part, color) in check.parts.iter().zip(colors) {
            let at = f64::midpoint(part.start, part.end);
            let pixel = crate::quiet_command(crate::media_tools::ffmpeg())
                .args(["-v", "error", "-ss", &format!("{at:.2}"), "-i"])
                .arg(&output)
                .args(["-frames:v", "1", "-vf", "crop=4:4:20:20,scale=1:1"])
                .args(["-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
                .output()
                .unwrap()
                .stdout;
            let expected: Vec<u8> = (0..3)
                .map(|channel| {
                    u8::from_str_radix(&color[1 + channel * 2..3 + channel * 2], 16).unwrap()
                })
                .collect();
            assert!(
                pixel
                    .iter()
                    .zip(&expected)
                    .all(|(found, want)| found.abs_diff(*want) < 60),
                "{color} at {at:.2} s: {pixel:?}"
            );
        }
        // Music placed from the third scene to the end of the fourth plays there alone.
        let tone = dir.path().join("tone.wav");
        assert!(
            crate::quiet_command(crate::media_tools::ffmpeg())
                .args(["-v", "error", "-f", "lavfi", "-i", "sine=f=600:d=1", "-y"])
                .arg(&tone)
                .status()
                .unwrap()
                .success()
        );
        let scene = |index, edge| crate::soundtrack::Anchor {
            of: crate::soundtrack::Of::Scene,
            index,
            edge,
            offset_ms: 0,
        };
        let sounds = super::EditTimeline {
            placed: vec![(
                crate::soundtrack::PlacedSound {
                    asset_id: 1,
                    role: crate::soundtrack::Role::BackgroundMusic,
                    from: scene(2, crate::soundtrack::Edge::Start),
                    to: Some(scene(3, crate::soundtrack::Edge::End)),
                    fade_in_ms: Some(0),
                    fade_out_ms: Some(0),
                    volume_db: None,
                    duck: None,
                    levels: Vec::new(),
                },
                tone,
            )],
            ..Default::default()
        };
        let scored = dir.path().join("scored");
        std::fs::create_dir(&scored).unwrap();
        let check = renderer
            .render_scenes(
                &crate::asset_root(&database),
                &scored,
                &scenes,
                &[],
                &format,
                SceneMusic {
                    first: None,
                    changes: &[],
                    featured: false,
                },
                &sounds,
            )
            .unwrap();
        let output = scored.join("1.mp4");
        for (index, part) in check.parts.iter().enumerate() {
            let at = f64::midpoint(part.start, part.end);
            let level = band_level(&output, at, 600);
            if (2..=3).contains(&index) {
                assert!(level > -40.0, "music in scene {index}: {level}");
            } else {
                assert!(level < -60.0, "no music in scene {index}: {level}");
            }
        }
    }

    #[test]
    fn an_edit_reads_only_the_animations_it_places() {
        use serde_json::json;
        let store = crate::WorkspaceStore::open(":memory:").unwrap();
        let workspace = store.create("Studio").unwrap().id;
        let card = |title: String| {
            json!({
                "title": title, "kind": "animation", "usage": "Title card",
                "durationSeconds": 2, "background": "#102030", "layers": [{"type": "text", "text": title, "assetId": null,
                "x": 0.5, "y": 0.5, "width": 0.8, "height": 0.2, "size": 0.08,
                "color": "#FFFFFF", "bold": true, "opacity": 1, "start": 0, "end": 2,
                "enter": "fade", "exit": "fade", "sound": "none", "clipStart": 0, "zoom": []}]
            })
        };
        // More animations than a run designs, as a plan with many library uses lists them; an
        // unplaced one that would not validate is never read.
        let mut animations: Vec<_> = (0..24).map(|index| card(format!("Card {index}"))).collect();
        animations[5] = json!({"title": "Broken"});
        let edit = |inserts: serde_json::Value| {
            json!({
                "animations": animations,
                "motion_inserts": inserts,
                "motion_overlays": [{"cut": 0, "animation": 23, "at_ms": 500}],
            })
        };
        let motion = store
            .edit_motion(
                workspace,
                &edit(json!([{"before_cut": 1, "animation": 20}])),
            )
            .unwrap();
        assert_eq!(motion.inserts_before(1).count(), 1);
        assert_eq!(motion.overlays_on(0).count(), 1);
        assert_eq!(motion.animations.len(), 2);
        let error = store
            .edit_motion(
                workspace,
                &edit(json!([{"before_cut": 0, "animation": 24}])),
            )
            .err()
            .unwrap();
        assert!(error.to_string().contains("does not include"), "{error}");
    }

    #[test]
    fn a_render_longer_than_the_lease_keeps_it() {
        use crate::{DraftSettings, RunOptions, WorkspaceStore};
        use std::time::Instant;
        let mut store = WorkspaceStore::open(":memory:").unwrap();
        let workspace = store.create("Studio").unwrap().id;
        let draft = store
            .create_video_draft(
                workspace,
                DraftSettings {
                    title: "Story".into(),
                    intent: "A long animation".into(),
                    profile_id: None,
                    source_ids: vec![],
                },
            )
            .unwrap();
        let run = store
            .enqueue_video_draft(workspace, draft.id, "key", &RunOptions::default())
            .unwrap()
            .id;
        let attempt = store.claim_generation(workspace).unwrap().unwrap().attempt;
        let renderer = super::ActiveRender {
            store: &store,
            workspace_id: workspace,
            run_id: run,
            attempt,
        };
        let lapse = || {
            store
                .0
                .execute(
                    "UPDATE generation_runs SET lease_until = unixepoch() - 1 WHERE id = ?1",
                    [run],
                )
                .unwrap();
        };
        // A step that outlived the lease renews it rather than failing.
        lapse();
        renderer.renew_lease().unwrap();
        let mut renewed = Instant::now();
        renderer.keep_lease(&mut renewed).unwrap();
        // A lease that lapsed while nobody took the run over, as when the computer slept in the
        // middle of a render, carries on and is renewed.
        lapse();
        renderer.keep_lease(&mut renewed).unwrap();
        renderer.confirm_lease().unwrap();
        renderer.renew_lease().unwrap();
        let held: i64 = store
            .0
            .query_row(
                "SELECT lease_until - unixepoch() FROM generation_runs WHERE id = ?1",
                [run],
                |row| row.get(0),
            )
            .unwrap();
        assert!(held > 0, "{held}");
        // The steps that record results, read the plan or write checkpoints don't refuse it either.
        lapse();
        store
            .checkpoint_generation(
                workspace,
                run,
                attempt,
                &serde_json::json!({"step": "render"}),
            )
            .unwrap();
        lapse();
        store
            .prepare_generation_plan(workspace, run, attempt)
            .unwrap();
        // Another attempt took over, so this one stops.
        store
            .0
            .execute(
                "UPDATE generation_runs SET attempt = attempt + 1 WHERE id = ?1",
                [run],
            )
            .unwrap();
        let lost = renderer.renew_lease().unwrap_err();
        assert!(lost.to_string().starts_with(super::LOST_LEASE), "{lost}");
        assert!(
            lost.to_string()
                .contains(&format!("attempt {}", attempt + 1)),
            "{lost}"
        );
        assert!(renderer.confirm_lease().is_err());
        // A cancelled run stops whatever the attempt.
        store
            .0
            .execute(
                "UPDATE generation_runs SET attempt = ?2, state = 'cancelled' WHERE id = ?1",
                [run, attempt],
            )
            .unwrap();
        let lost = renderer.confirm_lease().unwrap_err();
        assert!(lost.to_string().contains("run cancelled"), "{lost}");
        assert!(renderer.renew_lease().is_err());
    }

    #[test]
    fn music_changes_crossfade_at_their_scenes() {
        if crate::quiet_command(crate::media_tools::ffmpeg())
            .arg("-version")
            .output()
            .is_err()
        {
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let mut args: Vec<String> = [
            "-nostdin",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=48000:cl=stereo:d=9",
        ]
        .map(String::from)
        .to_vec();
        for frequency in [220, 440, 880] {
            let path = directory.path().join(format!("{frequency}.wav"));
            let made = crate::quiet_command(crate::media_tools::ffmpeg())
                .args(["-nostdin", "-v", "error", "-f", "lavfi", "-i"])
                .arg(format!("sine=f={frequency}:d=2"))
                .arg(&path)
                .status()
                .unwrap();
            assert!(made.success());
            args.extend([
                "-stream_loop".into(),
                "-1".into(),
                "-i".into(),
                path.to_string_lossy().into(),
            ]);
        }
        let stereo = "aformat=sample_rates=48000:channel_layouts=stereo";
        let bed = super::music_bed(vec![0.0, 3.0, 6.0], 9.0, stereo, false);
        let output = directory.path().join("bed.wav");
        args.extend([
            "-filter_complex".into(),
            format!("{bed}[0:a][bed]amix=inputs=2:duration=first[out]"),
        ]);
        args.extend([
            "-map".into(),
            "[out]".into(),
            "-y".into(),
            output.to_string_lossy().into(),
        ]);
        assert!(
            crate::quiet_command(crate::media_tools::ffmpeg())
                .args(&args)
                .status()
                .unwrap()
                .success()
        );
        let seconds = crate::source_transcripts::media_duration(&output).unwrap();
        assert!((seconds - 9.0).abs() < 0.05, "{seconds}");
        // Each track is heard in its own stretch.
        let pitch_at = |from: f64| {
            let report = crate::quiet_command(crate::media_tools::ffmpeg())
                .args([
                    "-nostdin",
                    "-v",
                    "info",
                    "-ss",
                    &from.to_string(),
                    "-t",
                    "0.5",
                    "-i",
                ])
                .arg(&output)
                .args(["-af", "aresample=8000,astats=metadata=0", "-f", "null", "-"])
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&report.stderr).into_owned();
            text.lines()
                .find_map(|line| line.split("Zero crossings rate: ").nth(1))
                .and_then(|value| value.trim().parse::<f64>().ok())
                .unwrap()
        };
        let (first, second, third) = (pitch_at(1.0), pitch_at(4.5), pitch_at(7.5));
        assert!(first < second && second < third, "{first} {second} {third}");
    }

    use super::{cut_audio_filter, duration_matches};

    #[test]
    fn cues_duck_the_footage_under_voice_and_keep_its_length() {
        let graph = super::cue_mix(&[
            (1.0, super::CueSound::Voice),
            (0.25, super::CueSound::Effect),
        ]);
        assert!(graph.contains("[1:a:0]") && graph.contains("adelay=delays=1000:all=1[c0]"));
        assert!(graph.contains("adelay=delays=250:all=1[c1]"));
        assert!(graph.contains("[base][key]sidechaincompress"));
        assert!(
            graph.ends_with("[ducked][voice][c1]amix=inputs=3:normalize=0:duration=first[audio]")
        );
        let effects_only = super::cue_mix(&[(0.0, super::CueSound::Effect)]);
        assert!(!effects_only.contains("sidechaincompress"));
        assert!(
            effects_only.ends_with("[base][c0]amix=inputs=2:normalize=0:duration=first[audio]")
        );

        // FFmpeg accepts the graph, and the result keeps the footage's length.
        let ffmpeg = crate::media_tools::ffmpeg();
        let dir = tempfile::tempdir().unwrap();
        let make = |name: &str, args: &[&str]| {
            let status = std::process::Command::new(ffmpeg)
                .args(["-nostdin", "-v", "error"])
                .args(args)
                .arg(dir.path().join(name))
                .status();
            status.is_ok_and(|status| status.success())
        };
        if !make(
            "footage.mp4",
            &[
                "-f",
                "lavfi",
                "-i",
                "color=c=blue:s=160x90:d=3",
                "-f",
                "lavfi",
                "-i",
                "sine=f=220:d=3",
                "-shortest",
                "-c:v",
                "libx264",
                "-c:a",
                "aac",
                "-y",
            ],
        ) {
            eprintln!("FFmpeg is unavailable; skipping the mix check");
            return;
        }
        assert!(make(
            "voice.wav",
            &["-f", "lavfi", "-i", "sine=f=440:d=1.5", "-y"]
        ));
        assert!(make(
            "effect.wav",
            &["-f", "lavfi", "-i", "sine=f=1800:d=0.2", "-y"]
        ));
        let status = std::process::Command::new(ffmpeg)
            .args(["-nostdin", "-v", "error", "-i"])
            .arg(dir.path().join("footage.mp4"))
            .arg("-i")
            .arg(dir.path().join("voice.wav"))
            .arg("-i")
            .arg(dir.path().join("effect.wav"))
            .arg("-filter_complex")
            .arg(&graph)
            .args([
                "-map", "0:v:0", "-map", "[audio]", "-c:v", "copy", "-c:a", "aac", "-y",
            ])
            .arg(dir.path().join("mixed.mp4"))
            .status()
            .unwrap();
        assert!(status.success());
        // The audio itself, not just the container, lasts past the last voice line.
        let probe = std::process::Command::new(crate::media_tools::ffprobe())
            .args([
                "-v",
                "error",
                "-select_streams",
                "a:0",
                "-show_entries",
                "stream=duration",
            ])
            .args(["-of", "csv=p=0"])
            .arg(dir.path().join("mixed.mp4"))
            .output()
            .unwrap();
        let seconds: f64 = String::from_utf8_lossy(&probe.stdout)
            .trim()
            .parse()
            .unwrap();
        assert!((seconds - 3.0).abs() < 0.2, "{seconds}");
    }

    #[test]
    fn a_preview_lays_voice_over_and_sound_effects_over_its_footage() {
        use crate::{DraftSettings, RunOptions, WorkspaceStore, generation_plan::ProductionStage};
        use serde_json::json;
        use std::path::Path;
        let ffmpeg = crate::media_tools::ffmpeg();
        let dir = tempfile::tempdir().unwrap();
        let make = |path: &Path, args: &[&str]| {
            std::process::Command::new(ffmpeg)
                .args(["-nostdin", "-v", "error"])
                .args(args)
                .arg(path)
                .status()
                .is_ok_and(|status| status.success())
        };
        let footage = dir.path().join("talk.mp4");
        if !make(
            &footage,
            &[
                "-f",
                "lavfi",
                "-i",
                "color=c=gray:s=320x180:d=4",
                "-f",
                "lavfi",
                "-i",
                "sine=f=220:d=4",
                "-shortest",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-y",
            ],
        ) {
            eprintln!("FFmpeg is unavailable; skipping the render check");
            return;
        }
        let effect = dir.path().join("whoosh.wav");
        assert!(make(
            &effect,
            &["-f", "lavfi", "-i", "sine=f=1800:d=0.3", "-y"]
        ));
        let database = dir.path().join("arrumo.db");
        let mut store = WorkspaceStore::open(&database).unwrap();
        let workspace = store.create("Studio").unwrap().id;
        let root = crate::asset_root(&database);
        let footage = store.import_asset(&root, workspace, &footage).unwrap().id;
        let effect = store.import_asset(&root, workspace, &effect).unwrap().id;
        let profile = store
            .create_profile(workspace, "Talks", "", None)
            .unwrap()
            .id;
        let draft = store
            .create_video_draft(
                workspace,
                DraftSettings {
                    title: "Talk".into(),
                    intent: "A short talk".into(),
                    profile_id: Some(profile),
                    source_ids: vec![footage],
                },
            )
            .unwrap();
        let options = RunOptions {
            autopilot: true,
            ..RunOptions::default()
        };
        let run = store
            .enqueue_video_draft(workspace, draft.id, "key", &options)
            .unwrap()
            .id;
        for (stage, result) in [
            (ProductionStage::Script, json!({"markdown": "## Hello"})),
            (
                ProductionStage::Assets,
                json!({"summary": "None", "asset_plan": []}),
            ),
        ] {
            let attempt = store.claim_generation(workspace).unwrap().unwrap().attempt;
            store
                .submit_production_result(workspace, run, attempt, stage, &result)
                .unwrap();
        }
        let attempt = store.claim_generation(workspace).unwrap().unwrap().attempt;
        let delivery = crate::delivery_directory(&database, workspace, run);
        std::fs::create_dir_all(&delivery).unwrap();
        let voice = format!("voice-{attempt}-0.wav");
        assert!(make(
            &delivery.join(&voice),
            &["-f", "lavfi", "-i", "sine=f=440:d=1", "-y"]
        ));
        // The second format is cut its own way, starting 0.8 s in: the voice line still plays
        // there, and the effect, whose moment is cut, is left out.
        let formats = store.list_profile_formats(workspace, profile).unwrap();
        let own_cut = formats.last().unwrap().id;
        let edit = json!({
            "summary": "Cut",
            "cuts": [{"asset_id": footage, "start_ms": 0, "end_ms": 4000}],
            "format_cuts": {own_cut.to_string(): [{"asset_id": footage, "start_ms": 800, "end_ms": 4000}]},
            "sound_cues": [{"cut": 0, "at_ms": 500, "asset_id": effect}],
            "voice_cues": [{"cut": 0, "at_ms": 1000, "text": "Hello", "file": voice}],
            // An animation that only shows a workspace clip, drawn over the cut.
            "animations": [{
                "title": "Inset", "kind": "animation", "usage": "Picture in picture",
                "durationSeconds": 2, "background": "#102030",
                "layers": [{"type": "video", "text": null, "assetId": footage, "x": 0.75, "y": 0.25,
                    "width": 0.3, "height": 0.3, "size": 0.05, "color": "#FFFFFF", "bold": false,
                    "opacity": 1, "start": 0, "end": 2, "enter": "fade", "exit": "fade",
                    "sound": "none", "clipStart": 0, "zoom": []}]
            }],
            "motion_inserts": [],
            "motion_overlays": [{"cut": 0, "animation": 0, "at_ms": 500}],
        });
        store
            .render_preview_videos(&database, workspace, run, attempt, &edit)
            .unwrap();
        let previews: Vec<std::path::PathBuf> = std::fs::read_dir(&delivery)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("preview-") && name.ends_with(".mp4"))
            })
            .collect();
        assert!(!previews.is_empty());
        for preview in previews {
            let probe = std::process::Command::new(crate::media_tools::ffprobe())
                .args([
                    "-v",
                    "error",
                    "-select_streams",
                    "a:0",
                    "-show_entries",
                    "stream=duration",
                ])
                .args(["-of", "csv=p=0"])
                .arg(&preview)
                .output()
                .unwrap();
            let seconds: f64 = String::from_utf8_lossy(&probe.stdout)
                .trim()
                .parse()
                .unwrap();
            let own = preview
                .to_string_lossy()
                .ends_with(&format!("-{own_cut}.mp4"));
            let expected = if own { 3.2 } else { 4.0 };
            assert!(
                (seconds - expected).abs() < 0.3,
                "the sound runs to the end: {seconds}"
            );
        }
        let main = store.edit_cues(&database, workspace, run, &edit).unwrap();
        assert_eq!(main.len(), 2);
        assert!(main.iter().all(|cue| cue.source.is_some()));
        // A sound effect that is not this workspace's audio is refused.
        let mut foreign = edit.clone();
        foreign["sound_cues"][0]["asset_id"] = json!(footage + 100);
        assert!(
            store
                .edit_cues(&database, workspace, run, &foreign)
                .is_err()
        );
    }

    /// A large preview through the real render: many cuts with animations between them, one cut
    /// whose overlays need several runs, more sound effects than one premix batch, and music.
    /// Run under a memory cap: `systemd-run --user --scope -p MemoryMax=2G cargo test ... --ignored`.
    /// `STRESS_EDGE` sets the footage and preview size (default 640) and `STRESS_MEMORY` the render
    /// memory level, to measure what each level needs.
    #[test]
    #[ignore = "stress: about a minute of rendering"]
    fn a_large_preview_keeps_every_cut_animation_and_sound() {
        use crate::{DraftSettings, RunOptions, WorkspaceStore, generation_plan::ProductionStage};
        use serde_json::{Value, json};
        use std::path::Path;
        let ffmpeg = crate::media_tools::ffmpeg();
        let dir = tempfile::tempdir().unwrap();
        let make = |path: &Path, args: &[&str]| {
            assert!(
                std::process::Command::new(ffmpeg)
                    .args(["-nostdin", "-v", "error"])
                    .args(args)
                    .arg(path)
                    .status()
                    .is_ok_and(|status| status.success())
            );
        };
        let edge: u32 = std::env::var("STRESS_EDGE")
            .ok()
            .and_then(|edge| edge.parse().ok())
            .unwrap_or(640);
        let footage = dir.path().join("talk.mp4");
        make(
            &footage,
            &[
                "-f",
                "lavfi",
                "-i",
                &format!(
                    "testsrc2=size={}x{}:rate=30:duration=40",
                    edge,
                    edge * 9 / 16
                ),
                "-f",
                "lavfi",
                "-i",
                "anullsrc=r=48000:cl=stereo:d=40",
                "-shortest",
                "-c:v",
                "libx264",
                "-threads",
                "2",
                "-preset",
                "ultrafast",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-y",
            ],
        );
        let effect = dir.path().join("beep.wav");
        make(&effect, &["-f", "lavfi", "-i", "sine=f=3300:d=0.3", "-y"]);
        let music = dir.path().join("music.wav");
        make(&music, &["-f", "lavfi", "-i", "sine=f=600:d=9", "-y"]);
        let database = dir.path().join("arrumo.db");
        let mut store = WorkspaceStore::open(&database).unwrap();
        store.set_preview_max_edge(Some(edge)).unwrap();
        if let Ok(level) = std::env::var("STRESS_MEMORY") {
            store
                .set_render_memory(Some(serde_json::from_value(json!(level)).unwrap()))
                .unwrap();
        }
        let workspace = store.create("Studio").unwrap().id;
        let root = crate::asset_root(&database);
        let footage = store.import_asset(&root, workspace, &footage).unwrap().id;
        let effect = store.import_asset(&root, workspace, &effect).unwrap().id;
        let music = store.import_asset(&root, workspace, &music).unwrap().id;
        let profile = store
            .create_profile(workspace, "Talks", "", None)
            .unwrap()
            .id;
        let draft = store
            .create_video_draft(
                workspace,
                DraftSettings {
                    title: "Talk".into(),
                    intent: "A long talk".into(),
                    profile_id: Some(profile),
                    source_ids: vec![footage],
                },
            )
            .unwrap();
        let options = RunOptions {
            autopilot: true,
            ..RunOptions::default()
        };
        let run = store
            .enqueue_video_draft(workspace, draft.id, "key", &options)
            .unwrap()
            .id;
        for (stage, result) in [
            (ProductionStage::Script, json!({"markdown": "## Hello"})),
            (
                ProductionStage::Assets,
                json!({"summary": "None", "asset_plan": []}),
            ),
        ] {
            let attempt = store.claim_generation(workspace).unwrap().unwrap().attempt;
            store
                .submit_production_result(workspace, run, attempt, stage, &result)
                .unwrap();
        }
        let attempt = store.claim_generation(workspace).unwrap().unwrap().attempt;

        let layer = |kind: &str, x: f64, y: f64, size: f64, color: &str| {
            json!({"type": kind, "text": null, "assetId": if kind == "video" { json!(footage) } else { json!(null) },
                "x": x, "y": y, "width": size, "height": size, "size": 0.05, "color": color,
                "bold": false, "opacity": 1, "start": 0, "end": 1, "enter": "none", "exit": "none",
                "sound": "none", "clipStart": 0, "zoom": []})
        };
        // Animation 0 is a full-frame magenta card placed between cuts.
        let mut animations = vec![
            json!({"title": "Card", "kind": "animation", "usage": "Between cuts",
            "durationSeconds": 1, "background": "#FF00FF",
            "layers": [layer("box", 0.5, 0.9, 0.05, "#FF00FF")]}),
        ];
        // Animations 1 to 8 are drawn over cut 10, each with a clip and three boxes; the last also
        // puts a green square in the top-right corner.
        for number in 1..=8 {
            let mut layers = vec![layer("video", 0.15, 0.2, 0.2, "#FFFFFF")];
            for index in 0..3 {
                layers.push(layer(
                    "box",
                    0.1 + 0.1 * index as f64,
                    0.85,
                    0.05,
                    "#FF0000",
                ));
            }
            if number == 8 {
                layers.push(layer("box", 0.85, 0.2, 0.2, "#00FF00"));
            }
            animations.push(json!({"title": format!("Overlay {number}"), "kind": "animation",
                "usage": "Over a cut", "durationSeconds": 1, "background": "#000000", "layers": layers}));
        }
        let cuts: Vec<Value> = (0..30)
            .map(|index| json!({"asset_id": footage, "start_ms": index * 1000, "end_ms": index * 1000 + 1000}))
            .collect();
        // 24 effects on the first cuts and the last one on the last cut.
        let mut sound_cues: Vec<Value> = (0..24)
            .map(|cut| json!({"cut": cut, "at_ms": 300, "asset_id": effect}))
            .collect();
        sound_cues.push(json!({"cut": 29, "at_ms": 300, "asset_id": effect}));
        let inserts: Vec<Value> = [5, 15, 25]
            .map(|cut| json!({"before_cut": cut, "animation": 0}))
            .to_vec();
        // STRESS_HEAVY_CUTS puts the same overlays on that many cuts from cut 10, so heavy cuts
        // render side by side at the levels that render several parts at once.
        let heavy: usize = std::env::var("STRESS_HEAVY_CUTS")
            .ok()
            .and_then(|count| count.parse().ok())
            .unwrap_or(1);
        let overlays: Vec<Value> = (10..10 + heavy)
            .flat_map(|cut| {
                (1..=8)
                    .map(move |animation| json!({"cut": cut, "animation": animation, "at_ms": 0}))
            })
            .collect();
        let edit = json!({
            "summary": "Cut",
            "cuts": cuts,
            "animations": animations,
            "motion_inserts": inserts,
            "motion_overlays": overlays,
            "sound_cues": sound_cues,
            "music": {"asset_id": music},
        });
        store
            .render_preview_videos(&database, workspace, run, attempt, &edit)
            .unwrap();

        let delivery = crate::delivery_directory(&database, workspace, run);
        let preview = std::fs::read_dir(&delivery)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("preview-") && name.ends_with(".mp4"))
            })
            .unwrap();
        let (width, height) = {
            let probe = std::process::Command::new(crate::media_tools::ffprobe())
                .args([
                    "-v",
                    "error",
                    "-select_streams",
                    "v:0",
                    "-show_entries",
                    "stream=width,height",
                    "-of",
                    "csv=p=0",
                ])
                .arg(&preview)
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&probe.stdout).trim().to_owned();
            let (width, height) = text.split_once(',').unwrap();
            (
                width.parse::<u32>().unwrap(),
                height.parse::<u32>().unwrap(),
            )
        };
        if let Ok(keep) = std::env::var("STRESS_KEEP") {
            std::fs::copy(&preview, keep).unwrap();
        }
        let seconds = crate::source_transcripts::media_duration(&preview).unwrap();
        assert!(
            (seconds - 33.0).abs() < 0.3,
            "30 cuts and 3 one-second inserts: {seconds}"
        );
        let pixel = |at: f64, x: f64, y: f64| -> [u8; 3] {
            let output = std::process::Command::new(ffmpeg)
                .args(["-v", "error", "-ss", &format!("{at:.2}"), "-i"])
                .arg(&preview)
                .args(["-frames:v", "1", "-vf"])
                .arg(format!(
                    "crop=4:4:{}:{},scale=1:1",
                    (x * f64::from(width)) as u32,
                    (y * f64::from(height)) as u32
                ))
                .args(["-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
                .output()
                .unwrap()
                .stdout;
            [output[0], output[1], output[2]]
        };
        let near = |[r, g, b]: [u8; 3], [er, eg, eb]: [u8; 3]| {
            r.abs_diff(er) < 60 && g.abs_diff(eg) < 60 && b.abs_diff(eb) < 60
        };
        // The inserts sit before cuts 5, 15 and 25, each pushing what follows a second later.
        for at in [5.5, 16.5, 27.5] {
            let found = pixel(at, 0.5, 0.4);
            assert!(
                near(found, [255, 0, 255]),
                "the card shows at {at} s: {found:?}"
            );
        }
        // Cut 10 starts at 11 s, after one insert; the last overlay's square is on top.
        let found = pixel(11.5, 0.85, 0.2);
        assert!(
            near(found, [0, 255, 0]),
            "the last overlay shows: {found:?}"
        );
        let level = |from: f64, filter: &str| -> f64 {
            let report = std::process::Command::new(ffmpeg)
                .args([
                    "-v",
                    "info",
                    "-ss",
                    &format!("{from:.2}"),
                    "-t",
                    "0.25",
                    "-i",
                ])
                .arg(&preview)
                .args([
                    "-af",
                    &format!("{filter},volumedetect"),
                    "-vn",
                    "-f",
                    "null",
                    "-",
                ])
                .output()
                .unwrap();
            String::from_utf8_lossy(&report.stderr)
                .lines()
                .find_map(|line| line.split("max_volume: ").nth(1))
                .and_then(|value| value.trim_end_matches(" dB").parse::<f64>().ok())
                .unwrap_or(-91.0)
        };
        // A narrow band between the music's harmonics (multiples of 600 Hz).
        let beeps = "bandpass=f=3300:width_type=q:w=30,bandpass=f=3300:width_type=q:w=30";
        // The last effect lands 0.3 s into the last cut, which starts at 32 s.
        assert!(
            level(32.3, beeps) > level(31.3, beeps) + 15.0,
            "the last effect plays"
        );
        let tune = "bandpass=f=600:width_type=q:w=8,bandpass=f=600:width_type=q:w=8";
        assert!(
            level(30.0, tune) > -45.0,
            "the music runs to the end: {}",
            level(30.0, tune)
        );
    }

    #[test]
    fn framing_fills_around_the_focus_and_old_cuts_still_fit() {
        use super::{Framing, PreviewCut};
        let fill = Framing::CENTRED.filter(1080, 1920, 4.0);
        assert!(
            fill.starts_with(
                "scale=1080:1920:force_original_aspect_ratio=increase,crop=1080:1920:"
            )
        );
        assert!(!fill.contains("t/"), "a still focus doesn't move: {fill}");
        let pan = Framing {
            to_x: Some(800),
            ..Framing::CENTRED
        }
        .filter(1080, 1920, 4.0);
        assert!(pan.contains("t/4.000"), "{pan}");
        let fit = Framing {
            fill: false,
            ..Framing::CENTRED
        }
        .filter(1080, 1920, 4.0);
        assert!(fit.contains("force_original_aspect_ratio=decrease,pad="));
        let old: PreviewCut = serde_json::from_value(
            serde_json::json!({"asset_id": 1, "start_ms": 0, "end_ms": 900}),
        )
        .unwrap();
        assert_eq!(old.framing, None);
    }

    #[test]
    fn cues_land_on_the_same_moment_in_a_format_cut_its_own_way() {
        use super::{AudioCue, PreviewCut, RenderClip, cue_position};
        let clip = |asset_id: i64, start_ms: u32, end_ms: u32| {
            let cut = Some(PreviewCut {
                asset_id,
                start_ms,
                end_ms,
                grade: None,
                framing: None,
            });
            RenderClip {
                asset_id,
                path: std::path::PathBuf::new(),
                cut,
                planned: cut,
                has_audio: true,
                size: (1920, 1080),
                audio: None,
            }
        };
        // The main edit's cut 1 is footage 7 from 10 s; the line starts 1.5 s into it.
        let cue = AudioCue {
            cut: 1,
            at: 1.5,
            path: std::path::PathBuf::new(),
            voice: true,
            source: Some((7, 11_500)),
        };
        let portrait = [clip(7, 11_000, 14_000), clip(3, 0, 2_000)];
        assert_eq!(cue_position(&cue, &portrait), Some((0, 0.5)));
        let without_that_moment = [clip(7, 12_000, 14_000)];
        assert_eq!(cue_position(&cue, &without_that_moment), None);
        let unanchored = AudioCue {
            source: None,
            ..cue
        };
        assert_eq!(
            cue_position(&unanchored, &without_that_moment),
            Some((1, 1.5))
        );
    }

    #[test]
    fn cut_audio_fades_in_and_out() {
        assert_eq!(
            cut_audio_filter(2000),
            "afade=t=in:st=0:d=0.03,afade=t=out:st=1.97:d=0.03,apad"
        );
        assert_eq!(
            cut_audio_filter(80),
            "afade=t=in:st=0:d=0.02,afade=t=out:st=0.06:d=0.02,apad"
        );
        assert_eq!(cut_audio_filter(3), "apad");
    }

    #[test]
    fn loudness_uses_the_measurement_and_skips_silence() {
        let loud = "[Parsed_loudnorm_0 @ 0x1]\n{\n\t\"input_i\" : \"-23.10\",\n\t\"input_tp\" : \"-6.02\",\n\t\"input_lra\" : \"3.40\",\n\t\"input_thresh\" : \"-33.30\",\n\t\"target_offset\" : \"0.12\"\n}\nsize=N/A";
        assert_eq!(
            super::loudness_pass(loud, "").as_deref(),
            Some(
                "loudnorm=I=-14:TP=-1.5:LRA=11:measured_I=-23.1:measured_TP=-6.02:measured_LRA=3.4:measured_thresh=-33.3:offset=0.12:linear=true,aresample=48000,asetpts=N/SR/TB"
            )
        );
        let silent = "{\"input_i\" : \"-inf\", \"input_tp\" : \"-inf\", \"input_lra\" : \"0.00\", \"input_thresh\" : \"-70.00\", \"target_offset\" : \"inf\"}";
        assert_eq!(super::loudness_pass(silent, ""), None);
        assert_eq!(super::loudness_pass("no report", ""), None);
        let room_tone = loud.replace("-23.10", "-52.00");
        assert_eq!(super::loudness_pass(&room_tone, ""), None);
    }

    #[test]
    fn loudness_limits_peaks_only_when_the_gain_would_clip_them() {
        let report = |integrated: &str, peak: &str| {
            format!(
                "{{\"input_i\" : \"{integrated}\", \"input_tp\" : \"{peak}\", \"input_lra\" : \"16.00\", \"input_thresh\" : \"-26.00\", \"target_offset\" : \"0.10\"}}"
            )
        };
        assert_eq!(
            super::peak_limiter(&report("-18.00", "-8.00")).as_deref(),
            Some("")
        );
        // A voice-over mix at -15.27 LUFS peaking at -1.41 dBTP: +1.27 dB of gain would clip.
        let limiter = super::peak_limiter(&report("-15.27", "-1.41")).unwrap();
        assert_eq!(
            limiter,
            "alimiter=limit=0.7023:attack=5:release=50:level=disabled,"
        );
        assert!(
            super::loudness_pass(&report("-15.30", "-3.10"), &limiter)
                .unwrap()
                .starts_with(
                    "alimiter=limit=0.7023:attack=5:release=50:level=disabled,loudnorm=I=-14:"
                )
        );
        assert_eq!(
            super::peak_limiter(&report("-40.00", "-0.10")).as_deref(),
            Some("alimiter=limit=0.0625:attack=5:release=50:level=disabled,")
        );
        assert_eq!(super::peak_limiter(&report("-60.00", "-30.00")), None);
    }

    #[test]
    fn loudness_resizes_the_limiter_until_the_gain_is_linear() {
        let report = |integrated: f64, peak: f64| {
            format!(
                "{{\"input_i\" : \"{integrated:.2}\", \"input_tp\" : \"{peak:.2}\", \"input_lra\" : \"16.00\", \"input_thresh\" : \"-26.00\", \"target_offset\" : \"0.10\"}}"
            )
        };
        // A limiter at ceiling c (dB) holds peaks at c and, here, costs a third of the dB it
        // removes from the -1.41 dBTP peaks in integrated loudness.
        let mut ceilings = Vec::new();
        let filter = super::settle_loudness(report(-15.27, -1.41), |limiter: &str| {
            let ratio: f64 = limiter["alimiter=limit=".len()..limiter.find(':').unwrap()]
                .parse()
                .unwrap();
            let ceiling = 20.0 * ratio.log10();
            ceilings.push(ceiling);
            Ok::<_, ()>(report(-15.27 - (-1.41 - ceiling) / 3.0, ceiling))
        })
        .unwrap()
        .unwrap();
        assert!(ceilings.len() >= 2, "{ceilings:?}");
        let measured = |name: &str| -> f64 {
            let start = filter.find(name).unwrap() + name.len();
            filter[start..].split(':').next().unwrap().parse().unwrap()
        };
        // loudnorm keeps the gain linear only while the peaks at full gain stay under -1.5 dBTP.
        assert!(
            measured("measured_TP=") + (-14.0 - measured("measured_I=")) <= -1.5,
            "{filter}"
        );
        assert!(filter.starts_with("alimiter=limit="));
        assert!(measured("measured_LRA=") <= measured(":LRA="), "{filter}");

        let quiet = super::settle_loudness(report(-18.0, -8.0), |_: &str| Err(()));
        assert!(quiet.unwrap().unwrap().starts_with("loudnorm="));
        assert_eq!(
            super::settle_loudness(report(-60.0, -30.0), |_: &str| Err(())),
            Ok(None)
        );
    }

    #[test]
    fn duration_allows_a_frame_per_part() {
        assert!(duration_matches(10.12, &[4.0, 6.0]));
        assert_eq!(super::Grade::NEUTRAL.clamped(), None);
        let warm = super::Grade {
            brightness: 40,
            contrast: 110,
            saturation: 100,
            warmth: 5,
        }
        .clamped()
        .unwrap();
        assert_eq!(warm.brightness, 15);
        assert_eq!(
            warm.filter(),
            "eq=brightness=0.15:contrast=1.10:saturation=1.00,colorbalance=rm=0.030:bm=-0.030:rh=0.015:bh=-0.015,"
        );
        assert!(!duration_matches(10.5, &[4.0, 6.0]));
        assert!(!duration_matches(8.0, &[4.0, 6.0]));
    }

    #[test]
    fn room_tone_carries_the_footage_sound_under_animations() {
        use serde_json::json;
        if without_ffmpeg("room tone") {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let footage = dir.path().join("talk.mp4");
        // A quiet 1 kHz hum throughout, under a loud 300 Hz voice that pauses from 2.5 s to 4.5 s.
        assert!(make_media(
            &footage,
            &[
                "-f",
                "lavfi",
                "-i",
                "color=c=gray:s=320x180:r=30:d=6",
                "-f",
                "lavfi",
                "-i",
                "aevalsrc='0.006*sin(2*PI*1000*t)+0.4*sin(2*PI*300*t)*not(between(t,2.5,4.5))':s=48000:d=6",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-shortest",
                "-y",
            ],
        ));
        let edit = |tone: bool| {
            move |ids: &[i64]| {
                json!({
                    "summary": "Cut",
                    "cuts": [{"asset_id": ids[0], "start_ms": 0, "end_ms": 2000},
                             {"asset_id": ids[0], "start_ms": 4500, "end_ms": 6000}],
                    "animations": [card(1.5, "#203040")],
                    "motion_inserts": [{"before_cut": 1, "animation": 0}],
                    "motion_overlays": [],
                    "room_tone": tone,
                })
            }
        };
        let silent = render_footage_edit(&dir.path().join("silent"), &[&footage], edit(false));
        let toned = render_footage_edit(&dir.path().join("toned"), &[&footage], edit(true));
        let hum = |video: &std::path::Path, at: f64| band_level(video, at, 1000);
        assert!(hum(&silent, 2.6) < -80.0, "{}", hum(&silent, 2.6));
        assert!(hum(&toned, 2.6) > -70.0, "{}", hum(&toned, 2.6));
        // The cuts keep their own sound, and the video its length.
        assert!((hum(&toned, 1.0) - hum(&silent, 1.0)).abs() < 3.0);
        let seconds = crate::source_transcripts::media_duration(&toned).unwrap();
        assert!((seconds - 5.0).abs() < 0.15, "{seconds}");
    }
}
