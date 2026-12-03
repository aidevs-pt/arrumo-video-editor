//! Transitions between storyboard scenes, and between the parts of a footage video.
//!
//! A transition never changes the video's length or when a scene starts: the outgoing scene runs
//! on for half the transition and the incoming scene starts half the transition early, and the
//! two overlap by the transition's length. A scene holds its last or first frame for that half;
//! footage plays the source frames around the cut where there are some. Narration, subtitles and
//! render checks keep the timings of the plain join.

use serde::{Deserialize, Serialize};
use std::{error::Error, fmt::Write, path::Path};

/// How one scene hands over to the next.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Transition {
    /// A straight cut.
    #[default]
    None,
    /// A cross-dissolve.
    Fade,
    /// The next scene pushes the current one off to the left.
    Push,
    /// The current scene zooms in and gives way to the next.
    Zoom,
    /// A fast horizontal blur between the scenes.
    Blur,
    /// Both scenes are faces of a cube that turns to the left.
    Cube,
    /// The current scene turns away like a card and the next turns in.
    Flip,
}

pub(crate) const TRANSITIONS: [&str; 7] = ["none", "fade", "push", "zoom", "blur", "cube", "flip"];

/// Frames per second scenes are rendered at.
const FPS: f64 = 30.0;
/// How far the camera sits from the screen in 3D transitions, in frame widths.
const CAMERA: f64 = 2.2;
/// The colour behind scenes as they turn in 3D.
const BACKDROP: &str = "0x0A0A0A";

impl Transition {
    pub(crate) fn is_none(&self) -> bool {
        *self == Self::None
    }

    pub(crate) fn seconds(self) -> f64 {
        match self {
            Self::None => 0.0,
            Self::Fade | Self::Push | Self::Blur => 0.5,
            Self::Zoom => 0.6,
            Self::Flip => 0.7,
            Self::Cube => 0.8,
        }
    }

    fn xfade(self) -> Option<&'static str> {
        match self {
            Self::Fade => Some("fade"),
            Self::Push => Some("slideleft"),
            Self::Zoom => Some("zoomin"),
            Self::Blur => Some("hblur"),
            Self::None | Self::Cube | Self::Flip => None,
        }
    }
}

/// The length of each join's transition in seconds: whole even frames, at most half of either
/// scene so a transition never eats a short scene.
pub(crate) fn join_seconds(lengths: &[f64], transitions: &[Transition]) -> Vec<f64> {
    lengths
        .windows(2)
        .zip(transitions)
        .map(|(pair, transition)| {
            let longest = transition.seconds().min(pair[0] / 2.0).min(pair[1] / 2.0);
            let frames = ((longest * FPS / 2.0).floor() * 2.0).max(0.0);
            frames / FPS
        })
        .collect()
}

/// An FFmpeg filter graph that joins video inputs `0..lengths.len()` (each `lengths[i]` seconds
/// long, `width` by `height`) into `[out]`, with `transitions[i]` between scene `i` and the next.
#[cfg(test)]
fn join_graph(lengths: &[f64], transitions: &[Transition], width: u32, height: u32) -> String {
    let joins = join_seconds(lengths, transitions);
    let pads = join_pads(&joins, lengths.len());
    chain_graph(lengths, &pads, &joins, transitions, width, height)
}

/// How long each scene holds its first and last frame: half of the transition on either side.
pub(crate) fn join_pads(joins: &[f64], scenes: usize) -> Vec<(f64, f64)> {
    (0..scenes)
        .map(|index| {
            let before = index
                .checked_sub(1)
                .and_then(|join| joins.get(join))
                .map_or(0.0, |seconds| seconds / 2.0);
            (
                before,
                joins.get(index).map_or(0.0, |seconds| seconds / 2.0),
            )
        })
        .collect()
}

/// How a joined video is finished: its pixel format, and how long it fades in from black and out
/// to black.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Look {
    pub pixel_format: &'static str,
    pub fade_in: f64,
    pub fade_out: f64,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            pixel_format: "yuv420p",
            fade_in: 0.0,
            fade_out: 0.0,
        }
    }
}

/// The join of inputs `0..lengths.len()`, each padded by `pads[i]` (before, after) and handed to
/// the next through `joins[i]` seconds of `transitions[i]`. A run of scenes joined with their own
/// pads can be joined again with no pads at all, so long storyboards join in batches.
#[cfg(test)]
pub(crate) fn chain_graph(
    lengths: &[f64],
    pads: &[(f64, f64)],
    joins: &[f64],
    transitions: &[Transition],
    width: u32,
    height: u32,
) -> String {
    chain_graph_of(
        &vec![1; lengths.len()],
        lengths,
        pads,
        joins,
        transitions,
        (width, height),
        Look::default(),
    )
}

/// `chain_graph` for pieces made of `files[i]` inputs each, played one after another, finished
/// with `look`.
fn chain_graph_of(
    files: &[usize],
    lengths: &[f64],
    pads: &[(f64, f64)],
    joins: &[f64],
    transitions: &[Transition],
    (width, height): (u32, u32),
    look: Look,
) -> String {
    let mut graph = String::new();
    let mut input = 0;
    let full: Vec<f64> = lengths
        .iter()
        .zip(pads)
        .map(|(length, (before, after))| before + length + after)
        .collect();
    for (index, (length, (before, after))) in lengths.iter().zip(pads).enumerate() {
        let count = files[index];
        let source = if count == 1 {
            format!("[{input}:v]")
        } else {
            let labels: String = (input..input + count)
                .map(|file| format!("[{file}:v]"))
                .collect();
            format!("{labels}concat=n={count}:v=1:a=0,")
        };
        input += count;
        let pixels = look.pixel_format;
        write!(
            graph,
            "{source}settb=1/{FPS},fps={FPS},setpts=PTS-STARTPTS,format={pixels},setsar=1,\
             trim=duration={length:.4},setpts=PTS-STARTPTS,\
             tpad=start_mode=clone:start_duration={before:.4}:stop_mode=clone:stop_duration={after:.4}[p{index}];"
        )
        .ok();
    }
    let mut current = "p0".to_owned();
    let mut elapsed = full.first().copied().unwrap_or(0.0);
    for (index, &seconds) in joins.iter().enumerate() {
        let next = format!("p{}", index + 1);
        let label = format!("j{index}");
        let offset = elapsed - seconds;
        let transition = transitions[index];
        match transition.xfade() {
            _ if seconds <= 0.0 => {
                write!(
                    graph,
                    "[{current}][{next}]concat=n=2:v=1:a=0,settb=1/{FPS}[{label}];"
                )
                .ok();
            }
            Some(kind) => {
                write!(
                    graph,
                    "[{current}][{next}]xfade=transition={kind}:duration={seconds:.4}:offset={offset:.4}[{label}];"
                )
                .ok();
            }
            None => turn(
                &mut graph, &current, &next, &label, transition, offset, seconds, width, height,
            ),
        }
        elapsed += full[index + 1] - if seconds > 0.0 { seconds } else { 0.0 };
        current = label;
    }
    let mut fades = String::new();
    if look.fade_in > 0.0 {
        write!(fades, "fade=t=in:st=0:d={:.4},", look.fade_in).ok();
    }
    if look.fade_out > 0.0 {
        write!(
            fades,
            "fade=t=out:st={:.4}:d={:.4},",
            (elapsed - look.fade_out).max(0.0),
            look.fade_out
        )
        .ok();
    }
    write!(graph, "[{current}]{fades}format={}[out]", look.pixel_format).ok();
    graph
}

/// One video to join: its files in the render folder, played one after another, their length
/// together, and its padding (before, after).
#[derive(Clone)]
pub(crate) struct Piece {
    pub names: Vec<String>,
    pub length: f64,
    pub pads: (f64, f64),
}

/// Joins the scene files `names` (in `directory`, `lengths[i]` seconds each) through their
/// transitions into the video-only file `output`, encoded with `encode`.
pub(crate) fn join_scene_video(
    directory: &Path,
    names: &[String],
    lengths: &[f64],
    transitions: &[Transition],
    size: (u32, u32),
    (output, encode): (&str, &[String]),
    check: &mut dyn FnMut() -> Result<(), Box<dyn Error>>,
) -> Result<(), Box<dyn Error>> {
    let joins = join_seconds(lengths, transitions);
    let pieces: Vec<Piece> = names
        .iter()
        .zip(lengths)
        .zip(join_pads(&joins, lengths.len()))
        .map(|((name, &length), pads)| Piece {
            names: vec![name.clone()],
            length,
            pads,
        })
        .collect();
    join_pieces(
        directory,
        pieces,
        &joins,
        transitions,
        (size, Look::default()),
        (output, encode),
        0,
        check,
    )
}

/// Joins `pieces` (files in `directory`) through `joins[i]` seconds of `transitions[i]` into the
/// video-only file `output`, finished with `look` and encoded with `encode`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn join_footage(
    directory: &Path,
    pieces: Vec<Piece>,
    joins: &[f64],
    transitions: &[Transition],
    size: (u32, u32),
    look: Look,
    (output, encode): (&str, &[String]),
    check: &mut dyn FnMut() -> Result<(), Box<dyn Error>>,
) -> Result<(), Box<dyn Error>> {
    join_pieces(
        directory,
        pieces,
        joins,
        transitions,
        (size, look),
        (output, encode),
        0,
        check,
    )
}

#[allow(clippy::too_many_arguments)]
fn join_pieces(
    directory: &Path,
    pieces: Vec<Piece>,
    joins: &[f64],
    transitions: &[Transition],
    ((width, height), look): ((u32, u32), Look),
    (output, encode): (&str, &[String]),
    depth: usize,
    check: &mut dyn FnMut() -> Result<(), Box<dyn Error>>,
) -> Result<(), Box<dyn Error>> {
    // Each open file holds decoder buffers (about 50 MB at 1080p with one decoding thread), so
    // longer storyboards join in batches as large as the render memory allows, and the batches are
    // joined again, keeping memory flat however many scenes there are. A footage piece may open
    // its source frames on either side too, so batches count files rather than pieces.
    let files = pieces
        .iter()
        .map(|piece| piece.names.len())
        .max()
        .unwrap_or(1);
    let batch = (crate::render_memory::budget().join_batch / files).max(2);
    if pieces.len() <= batch {
        let mut args: Vec<String> = ["-nostdin", "-v", "error"].map(String::from).to_vec();
        for piece in &pieces {
            for name in &piece.names {
                args.extend(["-threads", "1", "-i", name].map(String::from));
            }
        }
        let lengths: Vec<f64> = pieces.iter().map(|piece| piece.length).collect();
        let pads: Vec<(f64, f64)> = pieces.iter().map(|piece| piece.pads).collect();
        args.extend([
            "-filter_complex".into(),
            chain_graph_of(
                &pieces
                    .iter()
                    .map(|piece| piece.names.len())
                    .collect::<Vec<_>>(),
                &lengths,
                &pads,
                joins,
                transitions,
                (width, height),
                look,
            ),
            "-map".into(),
            "[out]".into(),
            "-an".into(),
        ]);
        args.extend(encode.iter().cloned());
        args.extend(["-y".into(), output.into()]);
        return crate::motion_spec::run_ffmpeg(directory, &args, check);
    }
    let threads = crate::render_memory::budget().encode_threads.to_string();
    let intermediate: Vec<String> = [
        "-r",
        "30",
        "-c:v",
        "libx264",
        "-crf",
        "12",
        "-preset",
        "fast",
        "-threads",
        &threads,
        "-pix_fmt",
        look.pixel_format,
    ]
    .map(String::from)
    .to_vec();
    let mut batches = Vec::new();
    let (mut outer_joins, mut outer_transitions) = (Vec::new(), Vec::new());
    for (index, start) in (0..pieces.len()).step_by(batch).enumerate() {
        let end = (start + batch).min(pieces.len());
        let name = format!("batch-{depth}-{index}.mp4");
        join_pieces(
            directory,
            pieces[start..end].to_vec(),
            &joins[start..end - 1],
            &transitions[start..end - 1],
            // Batches are faded, if at all, once they are joined.
            (
                (width, height),
                Look {
                    fade_in: 0.0,
                    fade_out: 0.0,
                    ..look
                },
            ),
            (&name, &intermediate),
            depth + 1,
            check,
        )?;
        let length = crate::source_transcripts::media_duration(&directory.join(&name))?;
        batches.push(Piece {
            names: vec![name],
            length,
            pads: (0.0, 0.0),
        });
        if end < pieces.len() {
            outer_joins.push(joins[end - 1]);
            outer_transitions.push(transitions[end - 1]);
        }
    }
    let joined = join_pieces(
        directory,
        batches.clone(),
        &outer_joins,
        &outer_transitions,
        ((width, height), look),
        (output, encode),
        depth + 1,
        check,
    );
    for batch in batches {
        for name in batch.names {
            let _ = std::fs::remove_file(directory.join(name));
        }
    }
    joined
}

/// Appends a 3D turn from `[current]` into `[next]` at `offset` seconds of `[current]`.
#[allow(clippy::too_many_arguments)]
fn turn(
    graph: &mut String,
    current: &str,
    next: &str,
    label: &str,
    transition: Transition,
    offset: f64,
    seconds: f64,
    width: u32,
    height: u32,
) {
    let frames = (seconds * FPS).round().max(2.0);
    let progress = format!("(0.5-0.5*cos(PI*min(in/{:.0}\\,1)))", frames - 1.0);
    let (outgoing, incoming) = match transition {
        Transition::Flip => (
            flip_corners(&format!("min(2*{progress}\\,1)"), false),
            flip_corners(&format!("max(2*{progress}-1\\,0)"), true),
        ),
        _ => (
            cube_corners(&progress, false),
            cube_corners(&progress, true),
        ),
    };
    let face = |corners: &str| {
        format!(
            "format=rgba,pad=iw+2:ih+2:1:1:color=black@0,\
             perspective={corners}:sense=destination:eval=frame,crop=iw-2:ih-2:1:1"
        )
    };
    write!(
        graph,
        "[{current}]split[{label}a][{label}b];\
         [{label}a]trim=duration={offset:.4},setpts=PTS-STARTPTS[{label}h];\
         [{label}b]trim=start={offset:.4}:duration={seconds:.4},setpts=PTS-STARTPTS,{out}[{label}o];\
         [{next}]split[{label}c][{label}d];\
         [{label}c]trim=duration={seconds:.4},setpts=PTS-STARTPTS,{inc}[{label}i];\
         [{label}d]trim=start={seconds:.4},setpts=PTS-STARTPTS[{label}r];\
         color=c={BACKDROP}:s={width}x{height}:r={FPS}:d={seconds:.4},format=rgba[{label}k];\
         [{label}k][{label}o]overlay=shortest=1[{label}m];\
         [{label}m][{label}i]overlay=shortest=1,format=yuv420p,setsar=1[{label}t];\
         [{label}h][{label}t][{label}r]concat=n=3:v=1:a=0,settb=1/{FPS}[{label}];",
        out = face(&outgoing),
        inc = face(&incoming),
    )
    .ok();
}

/// `perspective` corner options for one face of a cube turning left by `progress` (0 to 1) of a
/// quarter turn: the front face, or the right-hand face that turns to the front.
fn cube_corners(progress: &str, incoming: bool) -> String {
    let (cos, sin) = (
        format!("cos(PI/2*{progress})"),
        format!("sin(PI/2*{progress})"),
    );
    corners(|u| {
        if incoming {
            (
                format!("(W/2*{cos}+{u}*{sin})"),
                format!("(-W/2*{sin}+{u}*{cos})"),
            )
        } else {
            (
                format!("({u}*{cos}-W/2*{sin})"),
                format!("(-{u}*{sin}-W/2*{cos})"),
            )
        }
    })
}

/// `perspective` corner options for a card turning about its vertical centre line: the outgoing
/// card turns away by `progress` of a quarter turn, the incoming one turns in from the other side.
fn flip_corners(progress: &str, incoming: bool) -> String {
    let angle = if incoming {
        format!("(PI/2*(1-{progress}))")
    } else {
        format!("(-PI/2*{progress})")
    };
    let (cos, sin) = (format!("cos({angle})"), format!("sin({angle})"));
    corners(|u| (format!("({u}*{cos})"), format!("({u}*{sin})")))
}

/// Projects a face whose points at horizontal position `u` (from -W/2 to W/2) sit at `(x, z)`
/// relative to the screen centre, z pointing away from the viewer.
fn corners(place: impl Fn(&str) -> (String, String)) -> String {
    let mut options = Vec::with_capacity(4);
    for (index, (u, v)) in [(-1, -1), (1, -1), (-1, 1), (1, 1)].into_iter().enumerate() {
        let (x, z) = place(&format!("({u}*W/2)"));
        let scale = format!("({CAMERA}*W/({CAMERA}*W+{z}))");
        options.push(format!(
            "x{index}='W/2+{x}*{scale}':y{index}='H/2+({v}*H/2)*{scale}'"
        ));
    }
    options.join(":")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transitions_fit_inside_short_scenes_in_whole_frames() {
        let joins = join_seconds(
            &[4.0, 1.0, 4.0, 4.0],
            &[Transition::Cube, Transition::Fade, Transition::None],
        );
        assert!((joins[0] - 0.4667).abs() < 0.001, "{joins:?}");
        assert!((joins[1] - 0.4667).abs() < 0.001, "{joins:?}");
        assert_eq!(joins[2], 0.0);
    }

    #[test]
    fn joins_with_transitions_keep_the_total_length() {
        if crate::quiet_command(crate::media_tools::ffmpeg())
            .arg("-version")
            .output()
            .is_err()
        {
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let lengths = [1.5, 2.0, 1.2, 1.4, 1.0];
        let mut args: Vec<String> = ["-nostdin", "-v", "error"].map(String::from).to_vec();
        for (index, (length, colour)) in lengths
            .iter()
            .zip(["red", "blue", "green", "white", "yellow"])
            .enumerate()
        {
            let name = format!("{index}.mp4");
            let made = crate::quiet_command(crate::media_tools::ffmpeg())
                .args(["-nostdin", "-v", "error", "-f", "lavfi", "-i"])
                .arg(format!("color=c={colour}:s=160x90:r=30:d={length}"))
                .args(["-pix_fmt", "yuv420p", "-y"])
                .arg(directory.path().join(&name))
                .status()
                .unwrap();
            assert!(made.success());
            args.extend([
                "-i".to_owned(),
                directory.path().join(name).to_string_lossy().into(),
            ]);
        }
        let transitions = [
            Transition::Cube,
            Transition::Flip,
            Transition::None,
            Transition::Push,
        ];
        let graph = join_graph(&lengths, &transitions, 160, 90);
        let output = directory.path().join("joined.mp4");
        args.extend([
            "-filter_complex".into(),
            graph,
            "-map".into(),
            "[out]".into(),
        ]);
        args.extend(["-c:v", "libx264", "-y"].map(String::from));
        args.push(output.to_string_lossy().into());
        let status = crate::quiet_command(crate::media_tools::ffmpeg())
            .args(&args)
            .status()
            .unwrap();
        assert!(status.success());
        let seconds = crate::source_transcripts::media_duration(&output).unwrap();
        let total: f64 = lengths.iter().sum();
        assert!((seconds - total).abs() < 0.07, "{seconds} vs {total}");
    }

    #[test]
    fn long_storyboards_join_in_batches_like_one_join() {
        if crate::quiet_command(crate::media_tools::ffmpeg())
            .arg("-version")
            .output()
            .is_err()
        {
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let colours = ["red", "blue", "green", "white", "yellow", "black"];
        let scenes = 2 * crate::render_memory::budget().join_batch + 5;
        let lengths: Vec<f64> = (0..scenes)
            .map(|index| 0.8 + (index % 4) as f64 * 0.3)
            .collect();
        let names: Vec<String> = (0..scenes).map(|index| format!("s{index}.mp4")).collect();
        for (index, name) in names.iter().enumerate() {
            let made = crate::quiet_command(crate::media_tools::ffmpeg())
                .args(["-nostdin", "-v", "error", "-f", "lavfi", "-i"])
                .arg(format!(
                    "color=c={}:s=160x90:r=30:d={}",
                    colours[index % colours.len()],
                    lengths[index]
                ))
                .args(["-c:v", "libx264", "-pix_fmt", "yuv420p", "-y"])
                .arg(directory.path().join(name))
                .status()
                .unwrap();
            assert!(made.success());
        }
        let transitions: Vec<Transition> = (0..scenes)
            .map(|index| {
                [
                    Transition::Fade,
                    Transition::None,
                    Transition::Cube,
                    Transition::Push,
                ][index % 4]
            })
            .collect();
        let encode: Vec<String> = ["-c:v", "libx264", "-crf", "1", "-pix_fmt", "yuv420p"]
            .map(String::from)
            .to_vec();
        join_scene_video(
            directory.path(),
            &names,
            &lengths,
            &transitions,
            (160, 90),
            ("batched.mp4", &encode),
            &mut || Ok(()),
        )
        .unwrap();
        let mut args: Vec<String> = ["-nostdin", "-v", "error"].map(String::from).to_vec();
        for name in &names {
            args.extend(["-i".into(), name.clone()]);
        }
        args.extend([
            "-filter_complex".into(),
            join_graph(&lengths, &transitions, 160, 90),
            "-map".into(),
            "[out]".into(),
        ]);
        args.extend(encode.iter().cloned());
        args.extend(["-y".into(), "single.mp4".into()]);
        crate::motion_spec::run_ffmpeg(directory.path(), &args, &mut || Ok(())).unwrap();

        let total: f64 = lengths.iter().sum();
        let length = |name: &str| {
            crate::source_transcripts::media_duration(&directory.path().join(name)).unwrap()
        };
        assert!(
            (length("batched.mp4") - total).abs() < 0.05,
            "{}",
            length("batched.mp4")
        );
        assert!((length("batched.mp4") - length("single.mp4")).abs() < 0.04);
        let frame = |name: &str, at: f64| {
            crate::quiet_command(crate::media_tools::ffmpeg())
                .args(["-v", "error", "-ss", &format!("{at:.3}"), "-i"])
                .arg(directory.path().join(name))
                .args([
                    "-frames:v",
                    "1",
                    "-vf",
                    "scale=4:4",
                    "-f",
                    "rawvideo",
                    "-pix_fmt",
                    "rgb24",
                    "-",
                ])
                .output()
                .unwrap()
                .stdout
        };
        let mut at = 0.25;
        while at < total - 0.2 {
            let (one, other) = (frame("batched.mp4", at), frame("single.mp4", at));
            let off = one
                .iter()
                .zip(&other)
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap_or(255);
            assert!(off < 24, "frames differ at {at:.2} s by {off}");
            at += 0.37;
        }
    }
}
