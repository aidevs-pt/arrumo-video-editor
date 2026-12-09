//! What a footage video shows across its parts: a logo kept in a corner, a progress bar along an
//! edge and countdowns. They are drawn once over the joined picture, on each format's own timeline,
//! so they never jump at a join; the sound is copied untouched.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::clip_render::{PartKind, RenderedPart};
use crate::soundtrack::{Anchor, Layout};

const MAX_COUNTDOWNS: usize = 3;
/// A logo's longer side, in thousandths of the frame's shorter side.
const LOGO_SIZE: std::ops::RangeInclusive<u16> = 50..=300;
/// A progress bar's thickness, in thousandths of the frame's height.
const BAR_THICKNESS: std::ops::RangeInclusive<u16> = 4..=30;
/// A countdown's figure height, in thousandths of the frame's shorter side.
const COUNT_SIZE: std::ops::RangeInclusive<u16> = 50..=400;
/// Space between a corner item and the frame's edge, in thousandths of the shorter side.
const MARGIN: f64 = 0.04;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Spot {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    Centre,
}

const SPOTS: [(&str, Spot); 5] = [
    ("topLeft", Spot::TopLeft),
    ("topRight", Spot::TopRight),
    ("bottomLeft", Spot::BottomLeft),
    ("bottomRight", Spot::BottomRight),
    ("centre", Spot::Centre),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Edge {
    Top,
    Bottom,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub(crate) struct Logo {
    pub asset_id: i64,
    pub spot: Spot,
    pub size: u16,
    pub opacity: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<Anchor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<Anchor>,
    /// Shown over full-frame animations too, such as a title card.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub over_inserts: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub(crate) struct Progress {
    pub edge: Edge,
    /// `#RRGGBB`; the brand's first colour, or white, when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    pub thickness: u16,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub over_inserts: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub(crate) struct Countdown {
    pub at: Anchor,
    pub seconds: u16,
    pub spot: Spot,
    pub size: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
pub(crate) struct VideoOverlays {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logo: Option<Logo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<Progress>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub countdowns: Vec<Countdown>,
}

impl VideoOverlays {
    pub(crate) fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// The overlays an edit asks for; none when it asks for none or they are not valid.
pub(crate) fn read(edit: &Value) -> VideoOverlays {
    edit.get("video_overlays")
        .and_then(|overlays| serde_json::from_value(overlays.clone()).ok())
        .unwrap_or_default()
}

/// `#RRGGBB` as FFmpeg writes it, if it is one.
fn ffmpeg_color(color: &str) -> Option<String> {
    let hex = color.strip_prefix('#')?;
    (hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit()))
        .then(|| format!("0x{}", hex.to_ascii_uppercase()))
}

/// `true` only while no full-frame animation plays, unless `over` says to show over them too.
fn outside_inserts(parts: &[RenderedPart], over: bool) -> String {
    if over {
        return String::new();
    }
    parts
        .iter()
        .filter(|part| matches!(part.kind, PartKind::Insert { .. }))
        .map(|part| format!("*not(between(t,{:.4},{:.4}))", part.start, part.end))
        .collect()
}

/// Where an item of `w` by `h` sits at `spot` on a `width` by `height` frame.
fn place_at(spot: Spot, (w, h): (u32, u32), (width, height): (u32, u32)) -> (u32, u32) {
    let margin = (f64::from(width.min(height)) * MARGIN).round() as u32;
    let right = width.saturating_sub(w + margin);
    let bottom = height.saturating_sub(h + margin);
    match spot {
        Spot::TopLeft => (margin, margin),
        Spot::TopRight => (right, margin),
        Spot::BottomLeft => (margin, bottom),
        Spot::BottomRight => (right, bottom),
        Spot::Centre => (width.saturating_sub(w) / 2, height.saturating_sub(h) / 2),
    }
}

/// What the overlays need besides the joined picture: the logo's input number and size, the
/// countdown font's file name and the brand's first colour.
pub(crate) struct Drawing<'a> {
    pub logo: Option<(usize, (u32, u32))>,
    pub font: &'a str,
    pub brand_color: Option<&'a str>,
}

/// The graph that draws `overlays` over `[0:v]` into `[video]` for a video laid out as `layout`.
pub(crate) fn graph(
    overlays: &VideoOverlays,
    layout: &Layout<'_>,
    (width, height): (u32, u32),
    drawing: &Drawing<'_>,
) -> String {
    let duration = layout.parts.last().map_or(0.0, |part| part.end).max(0.001);
    let shorter = f64::from(width.min(height));
    let mut graph = String::new();
    let mut current = "0:v".to_owned();
    if let (Some(logo), Some((input, (lw, lh)))) = (&overlays.logo, drawing.logo) {
        let longest = shorter * f64::from(logo.size) / 1000.0;
        let scale = longest / f64::from(lw.max(lh));
        let even = |value: f64| ((value / 2.0).round() as u32 * 2).max(2);
        let (w, h) = (even(f64::from(lw) * scale), even(f64::from(lh) * scale));
        let (x, y) = place_at(logo.spot, (w, h), (width, height));
        let from = logo
            .from
            .as_ref()
            .and_then(|at| layout.seconds(at))
            .unwrap_or(0.0);
        let to = logo
            .to
            .as_ref()
            .and_then(|at| layout.seconds(at))
            .unwrap_or(duration);
        graph.push_str(&format!(
            "[{input}:v]scale={w}:{h},format=yuva420p,colorchannelmixer=aa={:.3}[logo];\
             [{current}][logo]overlay=x={x}:y={y}:eof_action=repeat:enable='between(t,{from:.4},{to:.4}){}'[withlogo];",
            f64::from(logo.opacity.min(100)) / 100.0,
            outside_inserts(layout.parts, logo.over_inserts),
        ));
        current = "withlogo".to_owned();
    }
    if let Some(progress) = &overlays.progress {
        let thickness =
            ((f64::from(height) * f64::from(progress.thickness) / 1000.0).round() as u32).max(2);
        let color = progress
            .color
            .as_deref()
            .or(drawing.brand_color)
            .and_then(ffmpeg_color)
            .unwrap_or_else(|| "0xFFFFFF".to_owned());
        let y = match progress.edge {
            Edge::Top => 0,
            Edge::Bottom => height - thickness,
        };
        graph.push_str(&format!(
            "color=c={color}:s={width}x{thickness}:r=30[bar];\
             [{current}][bar]overlay=x='-W+W*min(1,t/{duration:.4})':y={y}:shortest=1:enable='gte(t,0){}'[withbar];",
            outside_inserts(layout.parts, progress.over_inserts),
        ));
        current = "withbar".to_owned();
    }
    for (number, countdown) in overlays.countdowns.iter().enumerate() {
        let Some(start) = layout.seconds(&countdown.at) else {
            continue;
        };
        let end = (start + f64::from(countdown.seconds)).min(duration);
        let size = (shorter * f64::from(countdown.size) / 1000.0)
            .round()
            .max(8.0);
        let color = countdown
            .color
            .as_deref()
            .and_then(ffmpeg_color)
            .unwrap_or_else(|| "0xFFFFFF".to_owned());
        let margin = (shorter * MARGIN).round();
        let (x, y) = match countdown.spot {
            Spot::TopLeft => (format!("{margin}"), format!("{margin}")),
            Spot::TopRight => (format!("w-text_w-{margin}"), format!("{margin}")),
            Spot::BottomLeft => (format!("{margin}"), format!("h-text_h-{margin}")),
            Spot::BottomRight => (format!("w-text_w-{margin}"), format!("h-text_h-{margin}")),
            Spot::Centre => ("(w-text_w)/2".to_owned(), "(h-text_h)/2".to_owned()),
        };
        graph.push_str(&format!(
            "[{current}]drawtext=fontfile={font}:text='%{{eif\\:max(1\\,ceil({end:.4}-t))\\:d}}':\
             fontsize={size:.0}:fontcolor={color}:borderw={:.0}:bordercolor=black@0.6:x={x}:y={y}:\
             enable='between(t,{start:.4},{end:.4})'[count{number}];",
            (size / 20.0).max(1.0),
            font = drawing.font,
        ));
        current = format!("count{number}");
    }
    graph.push_str(&format!("[{current}]null[video]"));
    graph
}

/// Records the overlays the agent asked for in `edit["video_overlays"]`, keeping images it may
/// use and parts that exist. `cuts` and `inserts` map its numbers to the edit's, as for sounds.
pub(crate) fn place(
    edit: &mut Value,
    answer: &Value,
    images: &[i64],
    cuts: &[usize],
    inserts: &[Option<usize>],
) {
    let given = &answer["videoOverlays"];
    if !given.is_object() {
        return;
    }
    let number = |value: &Value| value.as_f64().filter(|value| value.is_finite());
    let thousandths = |value: &Value, range: std::ops::RangeInclusive<u16>| {
        number(value).map(|value| {
            ((value * 1000.0).round().max(0.0) as u16).clamp(*range.start(), *range.end())
        })
    };
    let anchor = |value: &Value| -> Option<Anchor> {
        let anchor = crate::soundtrack::anchor_from_answer(value, cuts, inserts, &[])?;
        serde_json::from_value(anchor).ok()
    };
    let spot = |value: &Value| {
        SPOTS
            .iter()
            .find(|(name, _)| Some(*name) == value.as_str())
            .map(|(_, spot)| *spot)
    };
    let color = |value: &Value| {
        value
            .as_str()
            .filter(|color| ffmpeg_color(color).is_some())
            .map(str::to_owned)
    };
    let logo = &given["logo"];
    let overlays = VideoOverlays {
        logo: logo["assetId"]
            .as_i64()
            .filter(|id| images.contains(id))
            .map(|asset_id| Logo {
                asset_id,
                spot: spot(&logo["corner"])
                    .filter(|spot| *spot != Spot::Centre)
                    .unwrap_or(Spot::TopRight),
                size: thousandths(&logo["size"], LOGO_SIZE).unwrap_or(120),
                opacity: number(&logo["opacity"])
                    .map_or(100, |value| (value.clamp(0.2, 1.0) * 100.0).round() as u8),
                from: anchor(&logo["from"]),
                to: anchor(&logo["to"]),
                over_inserts: logo["overAnimations"] == json!(true),
            }),
        progress: given["progressBar"].as_object().map(|_| {
            let bar = &given["progressBar"];
            Progress {
                edge: if bar["edge"] == json!("top") {
                    Edge::Top
                } else {
                    Edge::Bottom
                },
                color: color(&bar["color"]),
                thickness: thousandths(&bar["thickness"], BAR_THICKNESS).unwrap_or(8),
                over_inserts: bar["overAnimations"] == json!(true),
            }
        }),
        countdowns: given["countdowns"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|count| {
                Some(Countdown {
                    at: anchor(&count["at"])?,
                    seconds: number(&count["seconds"])?.round().clamp(1.0, 60.0) as u16,
                    spot: spot(&count["place"]).unwrap_or(Spot::Centre),
                    size: thousandths(&count["size"], COUNT_SIZE).unwrap_or(200),
                    color: color(&count["color"]),
                })
            })
            .take(MAX_COUNTDOWNS)
            .collect(),
    };
    if !overlays.is_empty() {
        edit["video_overlays"] = json!(overlays);
    }
}

/// The overlays as the agent writes them, to show in a revision's earlier cuts.
pub(crate) fn for_agent(edit: &Value) -> Value {
    let overlays = read(edit);
    let spot = |spot: Spot| {
        SPOTS
            .iter()
            .find(|(_, other)| *other == spot)
            .map_or("topRight", |(name, _)| name)
    };
    let anchor = |anchor: &Anchor| crate::soundtrack::anchor_for_agent(anchor);
    json!({
        "logo": overlays.logo.as_ref().map(|logo| json!({
            "assetId": logo.asset_id,
            "corner": spot(logo.spot),
            "size": f64::from(logo.size) / 1000.0,
            "opacity": f64::from(logo.opacity) / 100.0,
            "from": logo.from.as_ref().map(anchor),
            "to": logo.to.as_ref().map(anchor),
            "overAnimations": logo.over_inserts,
        })),
        "progressBar": overlays.progress.as_ref().map(|bar| json!({
            "edge": match bar.edge { Edge::Top => "top", Edge::Bottom => "bottom" },
            "color": bar.color,
            "thickness": f64::from(bar.thickness) / 1000.0,
            "overAnimations": bar.over_inserts,
        })),
        "countdowns": overlays.countdowns.iter().map(|count| json!({
            "at": anchor(&count.at),
            "seconds": count.seconds,
            "place": spot(count.spot),
            "size": f64::from(count.size) / 1000.0,
            "color": count.color,
        })).collect::<Vec<_>>(),
    })
}

/// Lets the agent keep a logo on screen, run a progress bar and show countdowns.
pub(crate) fn with_schema(mut schema: Value, images: &[i64]) -> Value {
    let anchor = crate::soundtrack::anchor_schema(crate::soundtrack::Parts::Footage);
    let mut maybe_anchor = anchor.clone();
    maybe_anchor["type"] = json!(["object", "null"]);
    let color = json!({"type": ["string", "null"], "pattern": "^#[0-9A-Fa-f]{6}$"});
    let logo = if images.is_empty() {
        json!({"type": "null"})
    } else {
        json!({
            "type": ["object", "null"], "additionalProperties": false,
            "required": ["assetId", "corner", "size", "opacity", "from", "to", "overAnimations"],
            "properties": {
                "assetId": crate::inline_schema::checked(images),
                "corner": {"enum": ["topLeft", "topRight", "bottomLeft", "bottomRight"]},
                "size": {"type": "number", "minimum": 0.05, "maximum": 0.3},
                "opacity": {"type": "number", "minimum": 0.2, "maximum": 1},
                "from": maybe_anchor,
                "to": maybe_anchor,
                "overAnimations": {"type": "boolean"},
            },
        })
    };
    schema["properties"]["videoOverlays"] = json!({
        "type": "object", "additionalProperties": false,
        "required": ["logo", "progressBar", "countdowns"],
        "properties": {
            "logo": logo,
            "progressBar": {
                "type": ["object", "null"], "additionalProperties": false,
                "required": ["edge", "color", "thickness", "overAnimations"],
                "properties": {
                    "edge": {"enum": ["top", "bottom"]},
                    "color": color,
                    "thickness": {"type": "number", "minimum": 0.004, "maximum": 0.03},
                    "overAnimations": {"type": "boolean"},
                },
            },
            "countdowns": {"type": "array", "maxItems": MAX_COUNTDOWNS, "items": {
                "type": "object", "additionalProperties": false,
                "required": ["at", "seconds", "place", "size", "color"],
                "properties": {
                    "at": anchor,
                    "seconds": {"type": "integer", "minimum": 1, "maximum": 60},
                    "place": {"enum": SPOTS.map(|(name, _)| name)},
                    "size": {"type": "number", "minimum": 0.05, "maximum": 0.4},
                    "color": color,
                },
            }},
        },
    });
    if let Some(required) = schema["required"].as_array_mut() {
        required.push(json!("videoOverlays"));
    }
    schema
}

/// What the agent is told about overlays across the video, titles and end screens.
pub(crate) const GUIDE: &str = "\n\nvideoOverlays run across the whole video. logo keeps a \
    workspace image, such as the brand's logo, in a corner (size is its longer side as a fraction \
    of the frame's shorter side, from and to are points as for the soundtrack, null for the whole \
    video), off full-frame animations unless overAnimations. progressBar fills along the top or \
    bottom edge as the video plays, in the brand's first colour when color is null. countdowns \
    count down whole seconds from a point, such as before a reveal. Leave logo and progressBar \
    null and countdowns empty unless the creator or the profile asks for them. Titles, lower \
    thirds naming a speaker and callouts are animations: place them over a cut. An end screen \
    for YouTube is a full-frame animation in the last 5 to 20 seconds of a video of at least 25 \
    seconds; YouTube lays up to four elements (videos, playlists, subscribe, links) over it where \
    the creator places them, so keep its text to one short call to action and leave most of the \
    frame as calm background for those elements.";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::soundtrack::{Edge as AnchorEdge, Of};

    fn parts() -> Vec<RenderedPart> {
        vec![
            RenderedPart {
                kind: PartKind::Insert { before_cut: 0 },
                start: 0.0,
                end: 2.0,
            },
            RenderedPart {
                kind: PartKind::Cut(0),
                start: 2.0,
                end: 12.0,
            },
            RenderedPart {
                kind: PartKind::Cut(1),
                start: 12.0,
                end: 20.0,
            },
            RenderedPart {
                kind: PartKind::Insert { before_cut: 2 },
                start: 20.0,
                end: 25.0,
            },
        ]
    }

    fn answer() -> Value {
        json!({"videoOverlays": {
            "logo": {"assetId": 4, "corner": "bottomLeft", "size": 0.5, "opacity": 0.1,
                     "from": {"of": "cut", "index": 1, "edge": "start", "offsetSeconds": 0},
                     "to": null, "overAnimations": false},
            "progressBar": {"edge": "top", "color": "#12ab34", "thickness": 0.5, "overAnimations": true},
            "countdowns": [
                {"at": {"of": "animation", "index": 0, "edge": "start", "offsetSeconds": -3},
                 "seconds": 90, "place": "centre", "size": 0.2, "color": "red"},
                {"at": {"of": "cut", "index": 7, "edge": "start", "offsetSeconds": 0},
                 "seconds": 3, "place": "centre", "size": 0.2, "color": null}
            ]
        }})
    }

    #[test]
    fn answers_keep_their_ranges_and_parts_that_exist() {
        let mut edit = json!({});
        place(&mut edit, &answer(), &[4], &[0, 1], &[Some(1)]);
        let overlays = read(&edit);
        let logo = overlays.logo.as_ref().unwrap();
        assert_eq!(
            (logo.spot, logo.size, logo.opacity),
            (Spot::BottomLeft, 300, 20)
        );
        assert_eq!(logo.from.unwrap().of, Of::Cut);
        let bar = overlays.progress.as_ref().unwrap();
        assert_eq!(
            (bar.edge, bar.thickness, bar.color.as_deref()),
            (Edge::Top, 30, Some("#12ab34"))
        );
        // The countdown at a cut the edit dropped is left out; a colour that is not hex is unset.
        assert_eq!(overlays.countdowns.len(), 1);
        let count = &overlays.countdowns[0];
        assert_eq!(
            (count.seconds, count.color.as_ref(), count.at.of),
            (60, None, Of::Insert)
        );
        // The agent sees what it wrote, in the edit's numbers, and gets the same back.
        let mut again = json!({});
        place(
            &mut again,
            &json!({"videoOverlays": for_agent(&edit)}),
            &[4],
            &[0, 1],
            &[Some(0), Some(1)],
        );
        assert_eq!(read(&again), overlays);
        // Nothing asked, nothing stored.
        let mut plain = json!({});
        place(
            &mut plain,
            &json!({"videoOverlays": {"logo": null, "progressBar": null, "countdowns": []}}),
            &[4],
            &[0],
            &[],
        );
        assert!(plain.get("video_overlays").is_none());
    }

    #[test]
    fn the_graph_keeps_items_off_animations_and_inside_the_frame() {
        let parts = parts();
        let cuts = [(1, 0, 10_000), (1, 20_000, 28_000)];
        let layout = Layout {
            parts: &parts,
            inserts: &[0, 2],
            cuts: &cuts,
            clips: &cuts,
        };
        let overlays = VideoOverlays {
            logo: Some(Logo {
                asset_id: 4,
                spot: Spot::BottomRight,
                size: 100,
                opacity: 80,
                from: None,
                to: Some(Anchor {
                    of: Of::Cut,
                    index: 1,
                    edge: AnchorEdge::End,
                    offset_ms: -1000,
                }),
                over_inserts: false,
            }),
            progress: Some(Progress {
                edge: Edge::Bottom,
                color: None,
                thickness: 10,
                over_inserts: false,
            }),
            countdowns: vec![Countdown {
                at: Anchor {
                    of: Of::Insert,
                    index: 1,
                    edge: AnchorEdge::Start,
                    offset_ms: -3000,
                },
                seconds: 3,
                spot: Spot::Centre,
                size: 200,
                color: None,
            }],
        };
        let drawing = Drawing {
            logo: Some((1, (400, 200))),
            font: "font-heading-bold",
            brand_color: Some("#FF3366"),
        };
        let graph = graph(&overlays, &layout, (1080, 1920), &drawing);
        // A 108 by 54 logo, 43 pixels from the bottom right corner, until a second before the
        // second cut ends, and never over the cards.
        assert!(graph.contains("scale=108:54"), "{graph}");
        assert!(graph.contains("overlay=x=929:y=1823"), "{graph}");
        assert!(graph.contains("between(t,0.0000,19.0000)*not(between(t,0.0000,2.0000))*not(between(t,20.0000,25.0000))"), "{graph}");
        assert!(graph.contains("color=c=0xFF3366:s=1080x19"), "{graph}");
        assert!(graph.contains("min(1,t/25.0000)"), "{graph}");
        assert!(
            graph.contains("ceil(20.0000-t)") && graph.contains("between(t,17.0000,20.0000)"),
            "{graph}"
        );
        assert!(graph.ends_with("[count0]null[video]"), "{graph}");
    }

    #[test]
    fn every_overlay_option_makes_a_graph_ffmpeg_runs() {
        let dir = tempfile::tempdir().unwrap();
        let font = crate::quiet_command("fc-match")
            .args(["-f", "%{file}", "sans-serif:weight=bold"])
            .output()
            .ok()
            .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
            .filter(|path| std::path::Path::new(path).is_file());
        let Some(font) = font else {
            eprintln!("No font was found; skipping the overlay graph check");
            return;
        };
        std::fs::copy(&font, dir.path().join("font-heading-bold")).unwrap();
        let runs = |graph: &str, frame: (u32, u32)| {
            crate::quiet_command(crate::media_tools::ffmpeg())
                .args(["-v", "error", "-f", "lavfi", "-i"])
                .arg(format!(
                    "testsrc2=s=1280x720:r=30:d=4,scale={}:{}",
                    frame.0, frame.1
                ))
                .args(["-f", "lavfi", "-i", "testsrc=s=333x111:r=30:d=1"])
                .args(["-filter_complex", graph])
                .args(["-map", "[video]", "-f", "null", "-"])
                .current_dir(dir.path())
                .output()
                .map(|output| {
                    (
                        output.status.success(),
                        String::from_utf8_lossy(&output.stderr).into_owned(),
                    )
                })
        };
        if runs("[0:v]null[video]", (64, 64)).is_err() {
            eprintln!("FFmpeg is unavailable; skipping the overlay graph check");
            return;
        }
        let parts = [
            RenderedPart {
                kind: PartKind::Insert { before_cut: 0 },
                start: 0.0,
                end: 1.0,
            },
            RenderedPart {
                kind: PartKind::Cut(0),
                start: 1.0,
                end: 2.5,
            },
            RenderedPart {
                kind: PartKind::Cut(1),
                start: 2.5,
                end: 4.0,
            },
        ];
        let cuts = [(1, 0, 1_500), (1, 3_000, 4_500)];
        let layout = Layout {
            parts: &parts,
            inserts: &[0],
            cuts: &cuts,
            clips: &cuts,
        };
        let point = |of, index, edge, offset_ms| Anchor {
            of,
            index,
            edge,
            offset_ms,
        };
        for frame in [(360, 640), (641, 361), (1920, 1080)] {
            for (number, (_, spot)) in SPOTS.iter().enumerate() {
                let over = number % 2 == 0;
                let overlays = VideoOverlays {
                    logo: Some(Logo {
                        asset_id: 1,
                        spot: *spot,
                        size: if over {
                            *LOGO_SIZE.start()
                        } else {
                            *LOGO_SIZE.end()
                        },
                        opacity: 50,
                        from: Some(point(Of::Insert, 0, AnchorEdge::End, 0)),
                        to: Some(point(Of::Cut, 1, AnchorEdge::End, -500)),
                        over_inserts: over,
                    }),
                    progress: Some(Progress {
                        edge: if over { Edge::Top } else { Edge::Bottom },
                        color: over.then(|| "#123456".to_owned()),
                        thickness: if over {
                            *BAR_THICKNESS.start()
                        } else {
                            *BAR_THICKNESS.end()
                        },
                        over_inserts: over,
                    }),
                    countdowns: (0..MAX_COUNTDOWNS)
                        .map(|count| Countdown {
                            at: point(Of::Cut, count % 2, AnchorEdge::Start, -1000),
                            seconds: 1 + count as u16,
                            spot: *spot,
                            size: if over {
                                *COUNT_SIZE.start()
                            } else {
                                *COUNT_SIZE.end()
                            },
                            color: (count == 1).then(|| "#FFD23F".to_owned()),
                        })
                        .collect(),
                };
                let drawing = Drawing {
                    logo: Some((1, (333, 111))),
                    font: "font-heading-bold",
                    brand_color: None,
                };
                let graph = graph(&overlays, &layout, frame, &drawing);
                let (ok, errors) = runs(&graph, frame).unwrap();
                assert!(ok, "{graph}\n{errors}");
            }
        }
    }
}
