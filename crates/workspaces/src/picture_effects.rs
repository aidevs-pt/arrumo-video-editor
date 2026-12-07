//! Picture effects on a footage cut that keep its length: zooming over the cut and quick punch-ins,
//! turning, flipping and straightening, colour looks, a vignette, blurred or pixelated areas, a
//! blurred fill behind footage that fits inside the frame, and stabilising. Times are seconds into
//! the source, so a format that cuts the video its own way finds them at the same moment, and a
//! transition's extra frames hold the cut's first or last state.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::clip_render::Framing;
use crate::soundtrack::Footage;

/// The closest and furthest a cut may zoom, in percent of the framed picture.
const ZOOM_RANGE: std::ops::RangeInclusive<u16> = 100..=250;
/// A punch-in's zoom, in percent.
const PUNCH_RANGE: std::ops::RangeInclusive<u16> = 105..=200;
/// The most a cut is zoomed with everything together, as a factor.
const MOST_ZOOM: f64 = 3.0;
/// How long a punch-in takes to move in and out, in seconds.
const PUNCH_EASE: f64 = 0.12;
const MAX_PUNCHES: usize = 6;
const MAX_AREAS: usize = 4;
/// Straightening, in tenths of a degree either way.
const MOST_STRAIGHTEN: i16 = 100;
/// Stabilising moves the picture, so it is zoomed this much to keep its edges out of sight.
const STABILISE_ZOOM: f64 = 1.05;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Flip {
    Horizontal,
    Vertical,
}

/// A colour look, laid over the cut's grade.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Look {
    Warm,
    Cool,
    Vivid,
    Faded,
    Mono,
    Film,
    TealOrange,
}

impl Look {
    const ALL: [(&'static str, Self); 7] = [
        ("warm", Self::Warm),
        ("cool", Self::Cool),
        ("vivid", Self::Vivid),
        ("faded", Self::Faded),
        ("mono", Self::Mono),
        ("film", Self::Film),
        ("teal_orange", Self::TealOrange),
    ];

    fn filter(self) -> &'static str {
        match self {
            Self::Warm => {
                "colorbalance=rs=0.06:gs=0.01:bs=-0.06:rm=0.05:bm=-0.05,eq=saturation=1.05"
            }
            Self::Cool => "colorbalance=rs=-0.05:bs=0.06:rm=-0.04:bm=0.05,eq=saturation=0.97",
            Self::Vivid => "eq=contrast=1.08:saturation=1.3",
            Self::Faded => "curves=all='0/0.07 0.5/0.5 1/0.93',eq=saturation=0.82",
            Self::Mono => "hue=s=0,eq=contrast=1.08",
            Self::Film => {
                "curves=r='0/0.04 0.5/0.52 1/0.96':g='0/0.02 0.5/0.5 1/0.95':b='0/0.08 0.5/0.47 1/0.9',eq=saturation=0.9"
            }
            Self::TealOrange => "colorbalance=rs=-0.08:bs=0.08:rh=0.08:bh=-0.08,eq=saturation=1.1",
        }
    }
}

/// A zoom from one size to another, eased over the cut, in percent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct Zoom {
    pub from: u16,
    pub to: u16,
}

/// A quick zoom-in for emphasis, held from `from_ms` to `to_ms` in the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct Punch {
    pub from_ms: u32,
    pub to_ms: u32,
    pub percent: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Hide {
    Blur,
    Pixelate,
}

/// A part of the source picture hidden from `from_ms` to `to_ms`, such as a face, a screen or a
/// number plate. Positions are thousandths of the source's width and height from its top left;
/// the area glides to `to_x`, `to_y` over its time to follow what moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct Area {
    pub hide: Hide,
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_x: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_y: Option<u16>,
    pub from_ms: u32,
    pub to_ms: u32,
}

fn is_zero_u16(value: &u16) -> bool {
    *value == 0
}

fn is_zero_i16(value: &i16) -> bool {
    *value == 0
}

fn is_zero_u8(value: &u8) -> bool {
    *value == 0
}

/// A cut's picture effects. Every field is optional, so an edit without them renders as before.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct Effects {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zoom: Option<Zoom>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub punches: Vec<Punch>,
    /// Quarter turns clockwise, in degrees: 0, 90, 180 or 270.
    #[serde(default, skip_serializing_if = "is_zero_u16")]
    pub rotate: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flip: Option<Flip>,
    /// Tenths of a degree clockwise, to level a tilted horizon.
    #[serde(default, skip_serializing_if = "is_zero_i16")]
    pub straighten: i16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub look: Option<Look>,
    /// 0 to 100.
    #[serde(default, skip_serializing_if = "is_zero_u8")]
    pub vignette: u8,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub areas: Vec<Area>,
    /// Footage that fits inside the frame sits over a blurred, filled copy of itself instead of
    /// black bars.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub blurred_fill: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stabilise: bool,
}

impl Effects {
    pub(crate) fn is_plain(&self) -> bool {
        *self == Self::default()
    }

    /// Whether quarter turns put the picture on its side.
    fn sideways(&self) -> bool {
        self.rotate % 180 == 90
    }
}

/// Each of the edit's cuts' picture effects, in the edit's order; a cut without valid ones has
/// none.
pub(crate) fn read(edit: &Value) -> Vec<Effects> {
    edit["cuts"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|cut| {
            cut.get("effects")
                .and_then(|effects| serde_json::from_value(effects.clone()).ok())
                .unwrap_or_default()
        })
        .collect()
}

/// The effects of each cut a format plays: the edit's own cut, or the edit cut that holds the
/// format cut's start in the same footage.
pub(crate) fn for_clips(cuts: &[Footage], effects: &[Effects], clips: &[Footage]) -> Vec<Effects> {
    clips
        .iter()
        .enumerate()
        .map(|(index, clip)| {
            let holder = if cuts.get(index) == Some(clip) {
                Some(index)
            } else {
                let &(asset, start, _) = clip;
                cuts.iter()
                    .position(|&(other, from, to)| other == asset && (from..to).contains(&start))
            };
            holder
                .and_then(|holder| effects.get(holder).cloned())
                .unwrap_or_default()
        })
        .collect()
}

/// Where a render of a cut sits in its source, in seconds: the cut's own range, and the source
/// moment at the render's first frame. A transition's extra frames start before or after the cut.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Window {
    pub start: f64,
    pub end: f64,
    pub offset: f64,
}

/// The source moment of a frame, held to the cut's range.
fn source_time(window: Window) -> String {
    format!(
        "clip(t+{:.4},{:.4},{:.4})",
        window.offset, window.start, window.end
    )
}

/// A smooth 0 to 1 over `progress`, which is itself held to 0 to 1.
fn smooth(progress: &str) -> String {
    format!("(({progress})*({progress})*(3-2*({progress})))")
}

fn share(thousandths: u16) -> f64 {
    f64::from(thousandths.min(1000)) / 1000.0
}

/// The zoom factor at each frame: the zoom over the cut, each punch-in and stabilising together.
fn zoom_expression(effects: &Effects, window: Window) -> Option<String> {
    let time = source_time(window);
    let mut factors = Vec::new();
    if let Some(Zoom { from, to }) = effects.zoom {
        let (from, to) = (f64::from(from) / 100.0, f64::from(to) / 100.0);
        let length = window.end - window.start;
        if (to - from).abs() > 0.001 && length > 0.1 {
            let progress = format!("({time}-{:.4})/{length:.4}", window.start);
            factors.push(format!(
                "({from:.4}+({:.4})*{})",
                to - from,
                smooth(&progress)
            ));
        } else if (from - 1.0).abs() > 0.001 {
            factors.push(format!("{from:.4}"));
        }
    }
    for punch in &effects.punches {
        let (from, to) = (
            f64::from(punch.from_ms) / 1000.0,
            f64::from(punch.to_ms) / 1000.0,
        );
        let ease = PUNCH_EASE.min((to - from) / 3.0).max(0.001);
        let rise =
            format!("clip(min(({time}-{from:.4})/{ease:.4},({to:.4}-{time})/{ease:.4}),0,1)");
        factors.push(format!(
            "(1+{:.4}*{})",
            f64::from(punch.percent) / 100.0 - 1.0,
            smooth(&rise)
        ));
    }
    if effects.stabilise {
        factors.push(format!("{STABILISE_ZOOM:.2}"));
    }
    (!factors.is_empty()).then(|| format!("min({MOST_ZOOM:.1},{})", factors.join("*")))
}

/// Hides each area of the source picture, as a chain from one picture to the next.
fn hide_areas(effects: &Effects, window: Window, source: (u32, u32), label: &str) -> String {
    let time = source_time(window);
    let (width, height) = (f64::from(source.0), f64::from(source.1));
    let mut chain = String::new();
    for (number, area) in effects.areas.iter().enumerate() {
        let even = |value: f64| ((value / 2.0).round() * 2.0).max(2.0);
        let w = even(share(area.width) * width);
        let h = even(share(area.height) * height);
        let (from, to) = (
            f64::from(area.from_ms) / 1000.0,
            f64::from(area.to_ms) / 1000.0,
        );
        let progress = if to - from > 0.04 {
            format!("clip(({time}-{from:.4})/{:.4},0,1)", to - from)
        } else {
            "0".to_owned()
        };
        // The area's top left at each frame, kept inside the picture.
        let position = |at: u16, target: Option<u16>, size: f64, span: f64| {
            let at = share(at);
            let place = match target.map(share) {
                Some(target) if (target - at).abs() > 0.0005 => {
                    format!("({at:.4}+({:.4})*{progress})*{span:.1}", target - at)
                }
                _ => format!("{:.1}", at * span),
            };
            format!("trunc(clip({place},0,{:.1}))", (span - size).max(0.0))
        };
        let x = position(area.x, area.to_x, w, width);
        let y = position(area.y, area.to_y, h, height);
        let hide = match area.hide {
            Hide::Blur => format!("gblur=sigma={:.1}", (w.min(h) / 4.0).clamp(4.0, 80.0)),
            Hide::Pixelate => {
                let block = (height / 40.0).round().max(6.0) as u32;
                format!("pixelize=w={block}:h={block}")
            }
        };
        let tag = format!("{label}a{number}");
        chain.push_str(&format!(
            "split[{tag}m][{tag}c];[{tag}c]crop=w={w:.0}:h={h:.0}:x='{x}':y='{y}',{hide}[{tag}h];\
             [{tag}m][{tag}h]overlay=x='{x}':y='{y}':enable='between(t+{:.4},{from:.4},{to:.4})',",
            window.offset
        ));
    }
    chain
}

/// Turns, flips and straightens the picture. Straightening zooms just enough to keep the corners
/// filled.
fn orient(effects: &Effects, source: (u32, u32)) -> String {
    let mut chain = String::new();
    match effects.rotate {
        90 => chain.push_str("transpose=clock,"),
        180 => chain.push_str("hflip,vflip,"),
        270 => chain.push_str("transpose=cclock,"),
        _ => {}
    }
    match effects.flip {
        Some(Flip::Horizontal) => chain.push_str("hflip,"),
        Some(Flip::Vertical) => chain.push_str("vflip,"),
        None => {}
    }
    if effects.straighten != 0 {
        let angle = f64::from(effects.straighten.clamp(-MOST_STRAIGHTEN, MOST_STRAIGHTEN)) / 10.0;
        let radians = angle.to_radians();
        let (w, h) = if effects.sideways() {
            (f64::from(source.1), f64::from(source.0))
        } else {
            (f64::from(source.0), f64::from(source.1))
        };
        let grow = radians.cos().abs() + radians.sin().abs() * (w / h).max(h / w);
        let even = |value: f64| ((value / 2.0).round() * 2.0) as u32;
        chain.push_str(&format!(
            "rotate={radians:.5}:fillcolor=black,scale={}:{},crop={}:{},",
            even(w * grow),
            even(h * grow),
            even(w),
            even(h),
        ));
    }
    chain
}

/// The whole picture chain of a cut with effects, from its source to a `width` by `height` frame,
/// as one filter graph with a single input and output. `grade` is the cut's colour correction,
/// ending in a comma or empty; `source` is the source picture's size.
pub(crate) fn graph(
    effects: &Effects,
    grade: &str,
    framing: Option<Framing>,
    (width, height): (u32, u32),
    source: (u32, u32),
    window: Window,
    label: &str,
) -> String {
    let mut chain = String::new();
    if effects.stabilise {
        chain.push_str("deshake=edge=clamp,");
    }
    chain.push_str(&hide_areas(effects, window, source, label));
    chain.push_str(&orient(effects, source));
    chain.push_str(grade);
    if let Some(look) = effects.look {
        chain.push_str(look.filter());
        chain.push(',');
    }
    let framing = framing.unwrap_or(Framing {
        fill: false,
        ..Framing::CENTRED
    });
    let zoom = zoom_expression(effects, window);
    let time = source_time(window);
    let length = window.end - window.start;
    // The focus at each frame, gliding to the pan target over the cut.
    let centre = |from: u16, to: Option<u16>| {
        let from = share(from);
        match to.map(share) {
            Some(to) if (to - from).abs() > 0.001 && length > 0.1 => {
                let progress = format!("({time}-{:.4})/{length:.4}", window.start);
                format!("({from:.4}+({:.4})*{})", to - from, smooth(&progress))
            }
            _ => format!("{from:.4}"),
        }
    };
    let (cx, cy) = (
        centre(framing.x, framing.to_x),
        centre(framing.y, framing.to_y),
    );
    // Puts a `size` picture into a `view` window around the focus, zoomed when asked. FFmpeg's
    // crop keeps the size it first saw, so a picture that grows each frame is laid over a canvas
    // of the window's size instead.
    let place = |(pw, ph): (u32, u32), (vw, vh): (u32, u32), tag: &str| match &zoom {
        None => format!(
            "scale={pw}:{ph},crop={vw}:{vh}:'max(0,min(iw-ow,{cx}*iw-ow/2))':'max(0,min(ih-oh,{cy}*ih-oh/2))'"
        ),
        Some(zoom) => {
            let grown = |side: u32| format!("(trunc({side}*{zoom}/2)*2)");
            let offset = |side: u32, view: u32, focus: &str| {
                let grown = grown(side);
                format!("-clip({focus}*{grown}-{view}/2,0,{grown}-{view})")
            };
            format!(
                "scale={pw}:{ph},split[{tag}k][{tag}z];[{tag}k]crop={vw}:{vh}:0:0[{tag}c];\
                 [{tag}z]scale=w='{}':h='{}':eval=frame[{tag}g];\
                 [{tag}c][{tag}g]overlay=x='{}':y='{}':eval=frame",
                grown(pw),
                grown(ph),
                offset(pw, vw, &cx),
                offset(ph, vh, &cy),
            )
        }
    };
    let (sw, sh) = if effects.sideways() {
        (f64::from(source.1), f64::from(source.0))
    } else {
        (f64::from(source.0), f64::from(source.1))
    };
    let even_up = |value: f64, least: u32| (((value / 2.0).ceil() * 2.0) as u32).max(least);
    if framing.fill {
        let scale = (f64::from(width) / sw).max(f64::from(height) / sh);
        let cover = (even_up(sw * scale, width), even_up(sh * scale, height));
        chain.push_str(&place(cover, (width, height), &format!("{label}z")));
    } else {
        let scale = (f64::from(width) / sw).min(f64::from(height) / sh);
        let even = |value: f64, most: u32| (((value / 2.0).floor() * 2.0) as u32).clamp(2, most);
        let fitted = (even(sw * scale, width), even(sh * scale, height));
        let picture = place(fitted, fitted, &format!("{label}z"));
        if effects.blurred_fill {
            // Blurred at a quarter of the size, which looks the same and costs far less.
            let small = |side: u32| (side / 8 * 2).max(2);
            let (sw, sh) = (small(width), small(height));
            chain.push_str(&format!(
                "split[{label}f][{label}b];[{label}b]scale={sw}:{sh}:force_original_aspect_ratio=increase,\
                 crop={sw}:{sh},gblur=sigma=10,scale={width}:{height},eq=brightness=-0.06[{label}g];\
                 [{label}f]{picture}[{label}p];[{label}g][{label}p]overlay=(W-w)/2:(H-h)/2"
            ));
        } else {
            chain.push_str(&format!(
                "{picture},pad={width}:{height}:(ow-iw)/2:(oh-ih)/2"
            ));
        }
    }
    chain.push_str(",setsar=1,fps=30:start_time=0");
    if effects.vignette > 0 {
        let angle = std::f64::consts::FRAC_PI_3 * f64::from(effects.vignette.min(100)) / 100.0;
        chain.push_str(&format!(",vignette=angle={angle:.4}"));
    }
    chain
}

/// A cut's effects from the agent's answer, kept within their ranges and within the cut from
/// `start` to `end` seconds of its source. `None` when nothing would change.
pub(crate) fn from_answer(answer: Option<&Value>, start: f64, end: f64) -> Option<Effects> {
    let answer = answer.filter(|answer| answer.is_object())?;
    let number = |value: &Value| value.as_f64().filter(|value| value.is_finite());
    let ms = |seconds: f64| (seconds.clamp(start, end) * 1000.0).round() as u32;
    let fraction =
        |value: &Value| number(value).map(|value| (value.clamp(0.0, 1.0) * 1000.0).round() as u16);
    let percent = |value: &Value, range: std::ops::RangeInclusive<u16>| {
        number(value)
            .map(|value| ((value * 100.0).round() as u16).clamp(*range.start(), *range.end()))
    };
    let zoom = match (
        percent(&answer["zoomFrom"], ZOOM_RANGE),
        percent(&answer["zoomTo"], ZOOM_RANGE),
    ) {
        (Some(from), Some(to)) => Some(Zoom { from, to }),
        (Some(at), None) | (None, Some(at)) => Some(Zoom { from: at, to: at }),
        (None, None) => None,
    }
    .filter(|zoom| zoom.from != 100 || zoom.to != 100);
    let mut punches: Vec<Punch> = answer["punchIns"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|punch| {
            let from = ms(number(&punch["fromSeconds"])?);
            let to = ms(number(&punch["untilSeconds"])?);
            Some(Punch {
                from_ms: from,
                to_ms: to,
                percent: percent(&punch["zoom"], PUNCH_RANGE)?,
            })
        })
        .filter(|punch| punch.to_ms >= punch.from_ms + 200)
        .collect();
    punches.sort_by_key(|punch| punch.from_ms);
    // Overlapping punch-ins would multiply; the later one starts where the earlier ends.
    let mut kept: Vec<Punch> = Vec::new();
    for punch in punches {
        if kept.last().is_none_or(|last| punch.from_ms >= last.to_ms) {
            kept.push(punch);
        }
    }
    kept.truncate(MAX_PUNCHES);
    let areas: Vec<Area> = answer["hide"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|area| {
            let hide = match area["kind"].as_str()? {
                "blur" => Hide::Blur,
                "pixelate" => Hide::Pixelate,
                _ => return None,
            };
            let width = fraction(&area["width"])?.max(20);
            let height = fraction(&area["height"])?.max(20);
            let from = number(&area["fromSeconds"]).unwrap_or(start);
            let to = number(&area["untilSeconds"]).unwrap_or(end);
            let area = Area {
                hide,
                x: fraction(&area["x"])?.min(1000 - width),
                y: fraction(&area["y"])?.min(1000 - height),
                width,
                height,
                to_x: fraction(&area["toX"]).map(|x| x.min(1000 - width)),
                to_y: fraction(&area["toY"]).map(|y| y.min(1000 - height)),
                from_ms: ms(from),
                to_ms: ms(to),
            };
            (area.to_ms > area.from_ms).then_some(area)
        })
        .take(MAX_AREAS)
        .collect();
    let rotate = match number(&answer["rotate"]).map(|degrees| degrees.round() as i64) {
        Some(90) => 90,
        Some(180) => 180,
        Some(270) => 270,
        _ => 0,
    };
    let effects = Effects {
        zoom,
        punches: kept,
        rotate,
        flip: match answer["flip"].as_str() {
            Some("horizontal") => Some(Flip::Horizontal),
            Some("vertical") => Some(Flip::Vertical),
            _ => None,
        },
        straighten: number(&answer["straighten"])
            .map(|degrees| {
                ((degrees * 10.0).round() as i16).clamp(-MOST_STRAIGHTEN, MOST_STRAIGHTEN)
            })
            .unwrap_or(0),
        look: answer["look"]
            .as_str()
            .and_then(|name| Look::ALL.iter().find(|(key, _)| *key == name))
            .map(|(_, look)| *look),
        vignette: number(&answer["vignette"])
            .map(|value| value.round().clamp(0.0, 100.0) as u8)
            .unwrap_or(0),
        areas,
        blurred_fill: answer["blurredFill"] == json!(true),
        stabilise: answer["stabilise"] == json!(true),
    };
    (!effects.is_plain()).then_some(effects)
}

/// A cut's effects as the agent writes them, to show it an earlier edit.
pub(crate) fn for_agent(effects: &Effects) -> Value {
    let seconds = |ms: u32| f64::from(ms) / 1000.0;
    let fraction = |value: u16| f64::from(value) / 1000.0;
    json!({
        "zoomFrom": effects.zoom.map(|zoom| f64::from(zoom.from) / 100.0),
        "zoomTo": effects.zoom.map(|zoom| f64::from(zoom.to) / 100.0),
        "punchIns": effects.punches.iter().map(|punch| json!({
            "fromSeconds": seconds(punch.from_ms),
            "untilSeconds": seconds(punch.to_ms),
            "zoom": f64::from(punch.percent) / 100.0,
        })).collect::<Vec<_>>(),
        "rotate": effects.rotate,
        "flip": match effects.flip {
            Some(Flip::Horizontal) => "horizontal",
            Some(Flip::Vertical) => "vertical",
            None => "none",
        },
        "straighten": f64::from(effects.straighten) / 10.0,
        "look": effects.look.and_then(|look| Look::ALL.iter().find(|(_, other)| *other == look)).map_or("none", |(name, _)| name),
        "vignette": effects.vignette,
        "hide": effects.areas.iter().map(|area| json!({
            "kind": match area.hide { Hide::Blur => "blur", Hide::Pixelate => "pixelate" },
            "x": fraction(area.x), "y": fraction(area.y),
            "width": fraction(area.width), "height": fraction(area.height),
            "toX": area.to_x.map(fraction), "toY": area.to_y.map(fraction),
            "fromSeconds": seconds(area.from_ms), "untilSeconds": seconds(area.to_ms),
        })).collect::<Vec<_>>(),
        "blurredFill": effects.blurred_fill,
        "stabilise": effects.stabilise,
    })
}

/// The edit's cuts as the agent is shown them again, with their effects as it writes them.
pub(crate) fn cuts_for_agent(edit: &Value) -> Value {
    let mut cuts = edit["cuts"].clone();
    for cut in cuts.as_array_mut().into_iter().flatten() {
        if let Some(effects) = cut
            .get("effects")
            .and_then(|effects| serde_json::from_value::<Effects>(effects.clone()).ok())
        {
            cut["effects"] = for_agent(&effects);
        }
    }
    crate::cut_timing::add_for_agent(&mut cuts);
    crate::cut_layers::add_for_agent(&mut cuts);
    crate::custom_filter::add_for_agent(&mut cuts);
    cuts
}

/// Lets the agent give each cut picture effects.
pub(crate) fn with_schema(mut schema: Value) -> Value {
    let number = |minimum: f64, maximum: f64| json!({"type": "number", "minimum": minimum, "maximum": maximum});
    let nullable = |minimum: f64, maximum: f64| json!({"type": ["number", "null"], "minimum": minimum, "maximum": maximum});
    let effects = json!({
        "type": ["object", "null"],
        "additionalProperties": false,
        "required": ["zoomFrom", "zoomTo", "punchIns", "rotate", "flip", "straighten", "look",
            "vignette", "hide", "blurredFill", "stabilise"],
        "properties": {
            "zoomFrom": nullable(1.0, 2.5),
            "zoomTo": nullable(1.0, 2.5),
            "punchIns": {"type": "array", "maxItems": MAX_PUNCHES, "items": {
                "type": "object", "additionalProperties": false,
                "required": ["fromSeconds", "untilSeconds", "zoom"],
                "properties": {
                    "fromSeconds": number(0.0, 86_400.0),
                    "untilSeconds": number(0.0, 86_400.0),
                    "zoom": number(1.05, 2.0),
                },
            }},
            "rotate": {"enum": [0, 90, 180, 270]},
            "flip": {"enum": ["none", "horizontal", "vertical"]},
            "straighten": number(-10.0, 10.0),
            "look": {"enum": ["none", "warm", "cool", "vivid", "faded", "mono", "film", "teal_orange"]},
            "vignette": {"type": "integer", "minimum": 0, "maximum": 100},
            "hide": {"type": "array", "maxItems": MAX_AREAS, "items": {
                "type": "object", "additionalProperties": false,
                "required": ["kind", "x", "y", "width", "height", "toX", "toY", "fromSeconds", "untilSeconds"],
                "properties": {
                    "kind": {"enum": ["blur", "pixelate"]},
                    "x": number(0.0, 1.0), "y": number(0.0, 1.0),
                    "width": number(0.02, 1.0), "height": number(0.02, 1.0),
                    "toX": nullable(0.0, 1.0), "toY": nullable(0.0, 1.0),
                    "fromSeconds": nullable(0.0, 86_400.0),
                    "untilSeconds": nullable(0.0, 86_400.0),
                },
            }},
            "blurredFill": {"type": "boolean"},
            "stabilise": {"type": "boolean"},
        },
    });
    let cut = &mut schema["properties"]["cuts"]["items"];
    if cut.is_object() {
        cut["properties"]["effects"] = effects;
        if let Some(required) = cut["required"].as_array_mut() {
            required.push(json!("effects"));
        }
    }
    schema
}

/// What the agent is told about picture effects.
pub(crate) const GUIDE: &str = "\n\nA cut may carry picture effects in effects; leave it null \
    for a cut that needs none, which is most of them. Times are seconds in the clip, like the \
    cut's own. zoomFrom and zoomTo zoom smoothly over the cut (1 is the framed picture, up to \
    2.5), for a slow push in or out; punchIns zoom in quickly for emphasis on a word or a detail \
    and back out, from fromSeconds to untilSeconds. rotate turns footage shot on its side, flip \
    mirrors it, and straighten levels a tilted horizon by up to 10 degrees. look gives the cut a \
    colour look; use one look across a video unless a change means something. vignette darkens \
    the edges (0 to 100, subtle is 20 to 40). hide blurs or pixelates a part of the source \
    picture, given as fractions of its width and height from the top left, such as a face, a \
    screen or a number plate, moving to toX and toY to follow it, between fromSeconds and \
    untilSeconds (null for the whole cut). blurredFill puts footage that fits inside the frame \
    over a blurred copy of itself instead of black bars. stabilise steadies shaky handheld \
    footage and zooms in slightly to hide the edges; it doubles the cut's render time, so use \
    it only where the shake shows.";

#[cfg(test)]
mod tests {
    use super::*;

    fn window() -> Window {
        Window {
            start: 2.0,
            end: 6.0,
            offset: 2.0,
        }
    }

    #[test]
    fn answers_keep_their_ranges_and_plain_cuts_have_none() {
        assert_eq!(from_answer(None, 0.0, 4.0), None);
        let plain = json!({"zoomFrom": null, "zoomTo": null, "punchIns": [], "rotate": 0,
            "flip": "none", "straighten": 0, "look": "none", "vignette": 0, "hide": [],
            "blurredFill": false, "stabilise": false});
        assert_eq!(from_answer(Some(&plain), 0.0, 4.0), None);
        let mut answer = plain.clone();
        answer["zoomFrom"] = json!(1.0);
        answer["zoomTo"] = json!(9.0);
        answer["punchIns"] = json!([
            {"fromSeconds": 3.0, "untilSeconds": 3.5, "zoom": 1.3},
            {"fromSeconds": 3.2, "untilSeconds": 3.8, "zoom": 1.3},
            {"fromSeconds": 1.0, "untilSeconds": 9.0, "zoom": 5.0},
            {"fromSeconds": 5.0, "untilSeconds": 5.1, "zoom": 1.5}
        ]);
        answer["straighten"] = json!(-30);
        answer["look"] = json!("film");
        answer["rotate"] = json!(45);
        answer["hide"] = json!([{"kind": "blur", "x": 0.95, "y": 0.1, "width": 0.2, "height": 0.1,
            "toX": null, "toY": 0.5, "fromSeconds": null, "untilSeconds": 3.0}]);
        let effects = from_answer(Some(&answer), 2.0, 6.0).unwrap();
        assert_eq!(effects.zoom, Some(Zoom { from: 100, to: 250 }));
        // The overlapping punch-in is dropped, the long one is held to the cut, the short one
        // is too short to read.
        assert_eq!(
            effects.punches,
            [Punch {
                from_ms: 2000,
                to_ms: 6000,
                percent: 200
            },]
        );
        assert_eq!(effects.straighten, -100);
        assert_eq!(effects.rotate, 0);
        assert_eq!(effects.look, Some(Look::Film));
        let area = effects.areas[0];
        assert_eq!(
            (area.x, area.width, area.to_y, area.from_ms, area.to_ms),
            (800, 200, Some(500), 2000, 3000)
        );
        // What the agent wrote comes back the same way on a revision.
        let shown = for_agent(&effects);
        assert_eq!(from_answer(Some(&shown), 2.0, 6.0), Some(effects.clone()));
        // Stored effects skip what is unset, so plain edits stay as they were.
        let stored = serde_json::to_value(&effects).unwrap();
        assert!(stored.get("flip").is_none() && stored.get("vignette").is_none());
        assert_eq!(serde_json::from_value::<Effects>(stored).unwrap(), effects);
    }

    #[test]
    fn effects_follow_a_format_cut_by_its_source_moment() {
        let cuts = [(1, 0, 4000), (2, 1000, 3000)];
        let zoomed = Effects {
            look: Some(Look::Mono),
            ..Effects::default()
        };
        let effects = [Effects::default(), zoomed.clone()];
        let format = [(2, 1500, 2500), (1, 0, 4000), (3, 0, 1000)];
        assert_eq!(
            for_clips(&cuts, &effects, &format),
            [zoomed, Effects::default(), Effects::default()]
        );
    }

    #[test]
    fn the_graph_zooms_on_source_time_and_holds_the_cut_edges() {
        let effects = Effects {
            zoom: Some(Zoom { from: 100, to: 150 }),
            punches: vec![Punch {
                from_ms: 3000,
                to_ms: 4000,
                percent: 130,
            }],
            vignette: 30,
            ..Effects::default()
        };
        let graph = graph(
            &effects,
            "",
            Some(Framing::CENTRED),
            (1080, 1920),
            (1920, 1080),
            window(),
            "x",
        );
        assert!(graph.contains("clip(t+2.0000,2.0000,6.0000)"), "{graph}");
        assert!(
            graph.contains("eval=frame") && graph.contains("crop=1080:1920"),
            "{graph}"
        );
        assert!(
            graph.ends_with(",setsar=1,fps=30:start_time=0,vignette=angle=0.3142"),
            "{graph}"
        );
        let fit = Effects {
            blurred_fill: true,
            rotate: 90,
            ..Effects::default()
        };
        let fitted = super::graph(
            &fit,
            "",
            Some(Framing {
                fill: false,
                ..Framing::CENTRED
            }),
            (1920, 1080),
            (1920, 1080),
            window(),
            "y",
        );
        // On its side, 1920 by 1080 footage fits a 1920 by 1080 frame at 606 by 1080.
        assert!(
            fitted.starts_with("transpose=clock,split[yf][yb]"),
            "{fitted}"
        );
        assert!(
            fitted.contains("[yf]scale=606:1080,crop=606:1080:"),
            "{fitted}"
        );
    }

    #[test]
    fn every_effect_makes_a_graph_ffmpeg_runs() {
        let runs = |graph: &str, source: (u32, u32)| {
            crate::quiet_command(crate::media_tools::ffmpeg())
                .args(["-v", "error", "-f", "lavfi", "-i"])
                .arg(format!("testsrc2=s={}x{}:r=30:d=1", source.0, source.1))
                .args(["-vf", graph, "-frames:v", "12", "-f", "null", "-"])
                .output()
                .map(|output| {
                    (
                        output.status.success(),
                        String::from_utf8_lossy(&output.stderr).into_owned(),
                    )
                })
        };
        if runs("null", (64, 64)).is_err() {
            eprintln!("FFmpeg is unavailable; skipping the effect graph check");
            return;
        }
        let window = Window {
            start: 0.0,
            end: 1.0,
            offset: 0.0,
        };
        let mut all = vec![Effects {
            zoom: Some(Zoom { from: 120, to: 180 }),
            punches: vec![Punch {
                from_ms: 200,
                to_ms: 600,
                percent: 150,
            }],
            flip: Some(Flip::Horizontal),
            straighten: -45,
            vignette: 60,
            areas: vec![
                Area {
                    hide: Hide::Pixelate,
                    x: 100,
                    y: 100,
                    width: 300,
                    height: 200,
                    to_x: Some(600),
                    to_y: Some(700),
                    from_ms: 0,
                    to_ms: 1000,
                },
                Area {
                    hide: Hide::Blur,
                    x: 0,
                    y: 0,
                    width: 1000,
                    height: 1000,
                    to_x: None,
                    to_y: None,
                    from_ms: 500,
                    to_ms: 800,
                },
            ],
            stabilise: true,
            ..Effects::default()
        }];
        for (_, look) in Look::ALL {
            all.push(Effects {
                look: Some(look),
                ..Effects::default()
            });
        }
        for rotate in [90, 180, 270] {
            all.push(Effects {
                rotate,
                flip: Some(Flip::Vertical),
                straighten: 30,
                ..Effects::default()
            });
        }
        for effects in &all {
            for fill in [true, false] {
                for blurred_fill in [false, true] {
                    let effects = Effects {
                        blurred_fill,
                        ..effects.clone()
                    };
                    let framing = Framing {
                        fill,
                        to_x: Some(900),
                        ..Framing::CENTRED
                    };
                    for (frame, source) in [
                        ((360, 640), (640, 360)),
                        ((640, 360), (360, 640)),
                        ((641, 361), (640, 480)),
                    ] {
                        let graph = graph(
                            &effects,
                            "eq=brightness=0.02,",
                            Some(framing),
                            frame,
                            source,
                            window,
                            "t",
                        );
                        let (ok, errors) = runs(&graph, source).unwrap();
                        assert!(ok, "{graph}\n{errors}");
                    }
                }
            }
        }
    }
}
