//! Pictures laid over a footage cut: another clip or a still image, as a cutaway over the whole
//! frame, a picture-in-picture box or one half of a split screen, for part of the cut. A layer can
//! pan and zoom (a still with a slow move), key out a green or blue screen, be see-through or blend
//! with the cut like a light leak. Layers are silent: the cut's own sound plays under them.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{io, path::Path};

use crate::Launch;
use crate::clip_render::Framing;
use crate::picture_effects::{Effects, Window, Zoom};

const MAX_LAYERS: usize = 2;
const SHORTEST_MS: u32 = 300;
const LONGEST_FADE_MS: u32 = 1000;
/// The key colours, and how close a colour must be to be keyed out.
const GREEN: &str = "0x00B140";
const BLUE: &str = "0x0047BB";
const KEY_SIMILARITY: f64 = 0.2;
const KEY_BLEND: f64 = 0.08;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Kind {
    Clip,
    Image,
}

/// Where a layer sits. A split puts the layer in that half and moves the cut's picture, centred
/// on its framing, to the other half.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Place {
    Full,
    Box,
    Left,
    Right,
    Top,
    Bottom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Key {
    Green,
    Blue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Blend {
    Screen,
    Multiply,
    Overlay,
    Lighten,
    Darken,
}

const PLACES: [(&str, Place); 6] = [
    ("full", Place::Full),
    ("box", Place::Box),
    ("left", Place::Left),
    ("right", Place::Right),
    ("top", Place::Top),
    ("bottom", Place::Bottom),
];
const BLENDS: [(&str, Blend); 5] = [
    ("screen", Blend::Screen),
    ("multiply", Blend::Multiply),
    ("overlay", Blend::Overlay),
    ("lighten", Blend::Lighten),
    ("darken", Blend::Darken),
];

fn is_full(value: &u8) -> bool {
    *value == 100
}

fn full() -> u8 {
    100
}

fn centre() -> u16 {
    500
}

fn is_zero(value: &u32) -> bool {
    *value == 0
}

/// One picture over a cut, from `from_ms` to `to_ms` of the cut as it plays. Box positions are
/// thousandths of the frame; focus and pan are thousandths of the layer's own picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct Layer {
    pub kind: Kind,
    pub asset_id: i64,
    /// Where a clip starts playing, in its own milliseconds.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub clip_start_ms: u32,
    pub from_ms: u32,
    pub to_ms: u32,
    pub place: Place,
    #[serde(default)]
    pub x: u16,
    #[serde(default)]
    pub y: u16,
    #[serde(default)]
    pub width: u16,
    #[serde(default)]
    pub height: u16,
    #[serde(default = "centre")]
    pub focus_x: u16,
    #[serde(default = "centre")]
    pub focus_y: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pan_to_x: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pan_to_y: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zoom: Option<Zoom>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<Key>,
    #[serde(default = "full", skip_serializing_if = "is_full")]
    pub opacity: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blend: Option<Blend>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub fade_ms: u32,
}

/// Each of the edit's cuts' layers, in the edit's order.
pub(crate) fn read(edit: &Value) -> Vec<Vec<Layer>> {
    edit["cuts"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|cut| {
            cut.get("layers")
                .and_then(|layers| serde_json::from_value(layers.clone()).ok())
                .unwrap_or_default()
        })
        .collect()
}

/// The layers of each cut a format plays. Layer times count from the cut's start, so only the
/// edit's own cuts carry them.
pub(crate) fn for_clips(
    cuts: &[crate::soundtrack::Footage],
    layers: &[Vec<Layer>],
    clips: &[crate::soundtrack::Footage],
) -> Vec<Vec<Layer>> {
    clips
        .iter()
        .enumerate()
        .map(|(index, clip)| {
            (cuts.get(index) == Some(clip))
                .then(|| layers.get(index).cloned())
                .flatten()
                .unwrap_or_default()
        })
        .collect()
}

/// The size a picture plays at, turned as its file asks.
pub(crate) fn picture_size(path: &Path) -> io::Result<(u32, u32)> {
    let output = crate::quiet_command(crate::media_tools::ffprobe())
        .args(["-v", "error", "-select_streams", "v:0", "-show_entries"])
        .args([
            "stream=width,height:stream_side_data=rotation",
            "-of",
            "json",
        ])
        .arg(path)
        .launch_output()?;
    let info: Value = serde_json::from_slice(&output.stdout).unwrap_or_default();
    let stream = &info["streams"][0];
    let side = |key: &str| {
        stream[key]
            .as_u64()
            .and_then(|value| u32::try_from(value).ok())
    };
    let turned = stream["side_data_list"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|data| data["rotation"].as_f64())
        .any(|degrees| (degrees.abs().round() as i64) % 180 == 90);
    match (side("width"), side("height")) {
        (Some(width), Some(height)) if width >= 2 && height >= 2 => Ok(if turned {
            (height, width)
        } else {
            (width, height)
        }),
        _ => Err(io::Error::other("A layer over a cut has no picture")),
    }
}

/// A layer's box on a `width` by `height` frame: its top left and size, in even pixels.
fn frame_box(layer: &Layer, (width, height): (u32, u32)) -> (u32, u32, u32, u32) {
    let even = |value: f64| ((value / 2.0).round() as u32 * 2).max(2);
    let (half_w, half_h) = (even(f64::from(width) / 2.0), even(f64::from(height) / 2.0));
    match layer.place {
        Place::Full => (0, 0, width, height),
        Place::Left => (0, 0, half_w, height),
        Place::Right => (width - half_w, 0, half_w, height),
        Place::Top => (0, 0, width, half_h),
        Place::Bottom => (0, height - half_h, width, half_h),
        Place::Box => {
            let share = |value: u16| f64::from(value.min(1000)) / 1000.0;
            let w = even(share(layer.width) * f64::from(width)).min(width);
            let h = even(share(layer.height) * f64::from(height)).min(height);
            let x = (share(layer.x) * f64::from(width)).round() as u32;
            let y = (share(layer.y) * f64::from(height)).round() as u32;
            (x.min(width - w), y.min(height - h), w, h)
        }
    }
}

/// The input arguments that open a layer's picture for `seconds`.
pub(crate) fn input(layer: &Layer, path: &Path, seconds: f64) -> Vec<String> {
    let mut args = Vec::new();
    match layer.kind {
        Kind::Clip => {
            args.extend(["-ss".into(), format!("{}ms", layer.clip_start_ms)]);
        }
        Kind::Image => {
            args.extend(["-loop", "1", "-framerate", "30"].map(String::from));
        }
    }
    args.extend(["-t".into(), format!("{seconds:.3}"), "-i".into()]);
    args.push(path.to_string_lossy().into_owned());
    args
}

/// Lays `layers` over `[{base}]` into `[{out}]`. `inputs[n]` is the input number and picture size
/// of layer `n`; `played` is the cut's length as it plays.
pub(crate) fn graph(
    layers: &[Layer],
    inputs: &[(usize, (u32, u32))],
    (width, height): (u32, u32),
    played: f64,
    (base, out): (&str, &str),
    label: &str,
) -> String {
    let mut graph = String::new();
    let mut current = base.to_owned();
    for (number, (layer, (input, size))) in layers.iter().zip(inputs).enumerate() {
        let tag = format!("{label}l{number}");
        let from = f64::from(layer.from_ms) / 1000.0;
        let to = (f64::from(layer.to_ms) / 1000.0).min(played);
        let seconds = (to - from).max(1.0 / 30.0);
        let (x, y, w, h) = frame_box(layer, (width, height));
        let framing = Framing {
            fill: true,
            x: layer.focus_x,
            y: layer.focus_y,
            to_x: layer.pan_to_x,
            to_y: layer.pan_to_y,
        };
        let moved = Effects {
            zoom: layer.zoom,
            ..Effects::default()
        };
        let picture = crate::picture_effects::graph(
            &moved,
            "",
            Some(framing),
            (w, h),
            *size,
            Window {
                start: 0.0,
                end: seconds,
                offset: 0.0,
            },
            &format!("{tag}f"),
        );
        let enable = format!("enable='between(t,{from:.4},{to:.4})'");
        // The layer starts at the cut's start, its first frame held until it shows.
        let shifted = format!("tpad=start_duration={from:.4}:start_mode=clone");
        let fade = || {
            if layer.fade_ms == 0 {
                return String::new();
            }
            let fade = (f64::from(layer.fade_ms) / 1000.0).min(seconds / 2.0);
            format!(
                ",fade=t=in:st={from:.4}:d={fade:.4}:alpha=1,fade=t=out:st={:.4}:d={fade:.4}:alpha=1",
                to - fade
            )
        };
        // A split moves the cut's picture, centred, into the other half while the layer shows.
        // Pictures are cropped at full colour resolution, so odd sizes keep their last column.
        if !matches!(layer.place, Place::Full | Place::Box) {
            let (other_x, other_y) = match layer.place {
                Place::Left => (w, 0),
                Place::Top => (0, h),
                _ => (0, 0),
            };
            let (keep_w, keep_h) = match layer.place {
                Place::Left | Place::Right => (width - w, height),
                _ => (width, height - h),
            };
            graph.push_str(&format!(
                "[{current}]split[{tag}m][{tag}k];[{tag}k]format=yuv444p,crop={keep_w}:{keep_h}:(iw-ow)/2:(ih-oh)/2[{tag}h];\
                 [{tag}m][{tag}h]overlay=x={other_x}:y={other_y}:{enable}[{tag}s];"
            ));
            current = format!("{tag}s");
        }
        graph.push_str(&format!("[{input}:v]{picture},{shifted}"));
        match layer.blend {
            Some(blend) => {
                let mode = BLENDS
                    .iter()
                    .find(|(_, other)| *other == blend)
                    .map_or("screen", |(name, _)| name);
                // Blended in RGB, as editors blend; the result fades in and out over the cut, not
                // to black.
                graph.push_str(&format!(
                    "[{tag}p];[{current}]split[{tag}b][{tag}r];[{tag}r]format=gbrp,crop={w}:{h}:{x}:{y}[{tag}c];\
                     [{tag}p]format=gbrp[{tag}q];[{tag}c][{tag}q]blend=all_mode={mode}:all_opacity={:.3},format=yuva420p{}[{tag}x];\
                     [{tag}b][{tag}x]overlay=x={x}:y={y}:{enable}[{tag}o];",
                    f64::from(layer.opacity.min(100)) / 100.0,
                    fade()
                ));
            }
            None => {
                graph.push_str(",format=yuva420p");
                if let Some(key) = layer.key {
                    let colour = match key {
                        Key::Green => GREEN,
                        Key::Blue => BLUE,
                    };
                    graph.push_str(&format!(
                        ",chromakey=color={colour}:similarity={KEY_SIMILARITY}:blend={KEY_BLEND}"
                    ));
                }
                if layer.opacity < 100 {
                    graph.push_str(&format!(
                        ",colorchannelmixer=aa={:.3}",
                        f64::from(layer.opacity) / 100.0
                    ));
                }
                graph.push_str(&fade());
                graph.push_str(&format!(
                    "[{tag}p];[{current}][{tag}p]overlay=x={x}:y={y}:{enable}:eof_action=repeat[{tag}o];"
                ));
            }
        }
        current = format!("{tag}o");
    }
    graph.push_str(&format!("[{current}]null[{out}]"));
    graph
}

/// A cut's layers from the agent's answer: clips and images it may use, within the cut as it
/// plays for `played` seconds.
pub(crate) fn from_answer(
    answer: Option<&Value>,
    played: f64,
    clips: &[i64],
    images: &[i64],
) -> Vec<Layer> {
    let number = |value: &Value| value.as_f64().filter(|value| value.is_finite());
    let played_ms = (played * 1000.0).round() as u32;
    let ms = |value: &Value, otherwise: u32| {
        number(value).map_or(otherwise, |seconds| {
            ((seconds * 1000.0).round().max(0.0) as u32).min(played_ms)
        })
    };
    let fraction =
        |value: &Value| number(value).map(|value| (value.clamp(0.0, 1.0) * 1000.0).round() as u16);
    answer
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|layer| {
            let asset_id = layer["assetId"].as_i64()?;
            let kind = match layer["kind"].as_str()? {
                "clip" if clips.contains(&asset_id) => Kind::Clip,
                "image" if images.contains(&asset_id) => Kind::Image,
                _ => return None,
            };
            let place = PLACES
                .iter()
                .find(|(name, _)| Some(*name) == layer["place"].as_str())
                .map_or(Place::Full, |(_, place)| *place);
            let (from_ms, to_ms) = (
                ms(&layer["fromSeconds"], 0),
                ms(&layer["untilSeconds"], played_ms),
            );
            let width = fraction(&layer["width"]).unwrap_or(300).max(100);
            let height = fraction(&layer["height"]).unwrap_or(300).max(100);
            let zoom = |key: &str| {
                number(&layer[key]).map(|zoom| (zoom.clamp(1.0, 2.5) * 100.0).round() as u16)
            };
            let blend = BLENDS
                .iter()
                .find(|(name, _)| Some(*name) == layer["blend"].as_str())
                .map(|(_, blend)| *blend);
            Some(Layer {
                kind,
                asset_id,
                clip_start_ms: match kind {
                    Kind::Clip => number(&layer["clipStartSeconds"])
                        .map_or(0, |seconds| (seconds.max(0.0) * 1000.0).round() as u32),
                    Kind::Image => 0,
                },
                from_ms,
                to_ms,
                place,
                x: fraction(&layer["x"]).unwrap_or(0).min(1000 - width),
                y: fraction(&layer["y"]).unwrap_or(0).min(1000 - height),
                width,
                height,
                focus_x: fraction(&layer["focusX"]).unwrap_or(500),
                focus_y: fraction(&layer["focusY"]).unwrap_or(500),
                pan_to_x: fraction(&layer["panToX"]),
                pan_to_y: fraction(&layer["panToY"]),
                zoom: match (zoom("zoomFrom"), zoom("zoomTo")) {
                    (Some(from), Some(to)) => Some(Zoom { from, to }),
                    (Some(at), None) | (None, Some(at)) => Some(Zoom { from: at, to: at }),
                    (None, None) => None,
                }
                .filter(|zoom| zoom.from != 100 || zoom.to != 100),
                // Keyed pixels have no colour to blend with, so a blended layer is never keyed.
                key: match layer["key"].as_str() {
                    Some("green") if blend.is_none() => Some(Key::Green),
                    Some("blue") if blend.is_none() => Some(Key::Blue),
                    _ => None,
                },
                opacity: number(&layer["opacity"]).map_or(100, |opacity| {
                    (opacity.clamp(0.1, 1.0) * 100.0).round() as u8
                }),
                blend,
                fade_ms: number(&layer["fadeSeconds"]).map_or(0, |seconds| {
                    ((seconds.max(0.0) * 1000.0).round() as u32).min(LONGEST_FADE_MS)
                }),
            })
            .filter(|layer| layer.to_ms >= layer.from_ms + SHORTEST_MS)
        })
        .take(MAX_LAYERS)
        .collect()
}

/// Puts the layers the agent gave each cut on the edit's cuts, which `cut_origins` maps back to
/// the answer's.
pub(crate) fn place(edit: &mut Value, answer: &Value, clips: &[i64], images: &[i64]) {
    let origins: Vec<usize> = edit["cut_origins"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|origin| usize::try_from(origin.as_u64()?).ok())
        .collect();
    let timings = crate::cut_timing::read(edit);
    for (index, cut) in edit["cuts"]
        .as_array_mut()
        .into_iter()
        .flatten()
        .enumerate()
    {
        let (Some(start), Some(end)) = (cut["start_ms"].as_u64(), cut["end_ms"].as_u64()) else {
            continue;
        };
        let (Ok(start), Ok(end)) = (u32::try_from(start), u32::try_from(end)) else {
            continue;
        };
        let played = timings
            .get(index)
            .map_or(f64::from(end - start) / 1000.0, |timing| {
                timing.played_seconds(start, end)
            });
        let given = origins
            .get(index)
            .and_then(|origin| answer["cuts"].get(*origin))
            .and_then(|given| given.get("layers"));
        let layers = from_answer(given, played, clips, images);
        if !layers.is_empty() {
            cut["layers"] = json!(layers);
        }
    }
}

/// A cut's layers as the agent writes them, to show it an earlier edit.
pub(crate) fn for_agent(layers: &[Layer]) -> Value {
    let seconds = |ms: u32| f64::from(ms) / 1000.0;
    let fraction = |value: u16| f64::from(value) / 1000.0;
    layers
        .iter()
        .map(|layer| {
            json!({
                "kind": match layer.kind { Kind::Clip => "clip", Kind::Image => "image" },
                "assetId": layer.asset_id,
                "clipStartSeconds": (layer.kind == Kind::Clip).then(|| seconds(layer.clip_start_ms)),
                "fromSeconds": seconds(layer.from_ms),
                "untilSeconds": seconds(layer.to_ms),
                "place": PLACES.iter().find(|(_, place)| *place == layer.place).map_or("full", |(name, _)| name),
                "x": fraction(layer.x), "y": fraction(layer.y),
                "width": fraction(layer.width), "height": fraction(layer.height),
                "focusX": fraction(layer.focus_x), "focusY": fraction(layer.focus_y),
                "panToX": layer.pan_to_x.map(fraction), "panToY": layer.pan_to_y.map(fraction),
                "zoomFrom": layer.zoom.map(|zoom| f64::from(zoom.from) / 100.0),
                "zoomTo": layer.zoom.map(|zoom| f64::from(zoom.to) / 100.0),
                "key": match layer.key { Some(Key::Green) => "green", Some(Key::Blue) => "blue", None => "none" },
                "opacity": f64::from(layer.opacity) / 100.0,
                "blend": layer.blend.and_then(|blend| BLENDS.iter().find(|(_, other)| *other == blend)).map_or("normal", |(name, _)| name),
                "fadeSeconds": seconds(layer.fade_ms),
            })
        })
        .collect()
}

/// Lets the agent lay clips and images over each cut.
pub(crate) fn with_schema(mut schema: Value, clips: &[i64], images: &[i64]) -> Value {
    if clips.is_empty() && images.is_empty() {
        return schema;
    }
    let mut assets: Vec<i64> = clips.iter().chain(images).copied().collect();
    // Footage can also be a library clip.
    assets.sort_unstable();
    assets.dedup();
    let unit = json!({"type": "number", "minimum": 0, "maximum": 1});
    let maybe_unit = json!({"type": ["number", "null"], "minimum": 0, "maximum": 1});
    let maybe_zoom = json!({"type": ["number", "null"], "minimum": 1, "maximum": 2.5});
    let maybe_seconds = json!({"type": ["number", "null"], "minimum": 0});
    let layers = json!({
        "type": "array",
        "maxItems": MAX_LAYERS,
        "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["kind", "assetId", "clipStartSeconds", "fromSeconds", "untilSeconds",
                "place", "x", "y", "width", "height", "focusX", "focusY", "panToX", "panToY",
                "zoomFrom", "zoomTo", "key", "opacity", "blend", "fadeSeconds"],
            "properties": {
                "kind": {"enum": ["clip", "image"]},
                "assetId": crate::inline_schema::checked(&assets),
                "clipStartSeconds": maybe_seconds,
                "fromSeconds": maybe_seconds,
                "untilSeconds": maybe_seconds,
                "place": {"enum": PLACES.map(|(name, _)| name)},
                "x": unit, "y": unit, "width": unit, "height": unit,
                "focusX": unit, "focusY": unit,
                "panToX": maybe_unit, "panToY": maybe_unit,
                "zoomFrom": maybe_zoom, "zoomTo": maybe_zoom,
                "key": {"enum": ["none", "green", "blue"]},
                "opacity": {"type": "number", "minimum": 0.1, "maximum": 1},
                "blend": {"enum": ["normal", "screen", "multiply", "overlay", "lighten", "darken"]},
                "fadeSeconds": {"type": "number", "minimum": 0, "maximum": 1},
            },
        },
    });
    let cut = &mut schema["properties"]["cuts"]["items"];
    if cut.is_object() {
        cut["properties"]["layers"] = layers;
        if let Some(required) = cut["required"].as_array_mut() {
            required.push(json!("layers"));
        }
    }
    schema
}

/// What the agent is told about layers.
pub(crate) const GUIDE: &str = "\n\nA cut may show up to two layers over it, each a clip or an \
    image by assetId, from fromSeconds to untilSeconds of the cut as it plays (null for its start \
    or end), while the cut's own sound carries on under them. place full covers the frame, such as \
    a cutaway to the product while the speaker talks; box puts a picture-in-picture at x and y \
    (its top left) with width and height, all fractions of the frame; left, right, top and bottom \
    fill that half for a split screen and move the cut, centred, to the other half. The layer fills \
    its place and is cropped around focusX and focusY; for a still, zoomFrom, zoomTo, panToX and \
    panToY move slowly over it. clipStartSeconds is where a clip layer starts playing. key green \
    or blue removes a green or blue screen behind the subject; opacity below 1 makes the layer \
    see-through; blend other than normal mixes it with the cut, such as screen for light leaks or \
    multiply for textures, and cannot be keyed. fadeSeconds fades it in and out. Return an empty \
    list for a cut without layers, which is most of them.";

/// The edit's cuts as the agent is shown them again, with their layers as it writes them.
pub(crate) fn add_for_agent(cuts: &mut Value) {
    for cut in cuts.as_array_mut().into_iter().flatten() {
        if let Some(layers) = cut
            .get("layers")
            .and_then(|layers| serde_json::from_value::<Vec<Layer>>(layers.clone()).ok())
        {
            cut["layers"] = for_agent(&layers);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn footage_that_is_also_a_library_clip_is_offered_once() {
        let schema = json!({"properties": {"cuts": {"items": {"type": "object", "properties": {}, "required": []}}}});
        let schema = with_schema(schema, &[4, 7, 4], &[7, 9]);
        let ids = &schema["properties"]["cuts"]["items"]["properties"]["layers"]["items"]["properties"]
            ["assetId"]["enum"];
        assert_eq!(ids, &json!([4, 7, 9]));
    }

    fn answer() -> Value {
        json!([
            {"kind": "clip", "assetId": 7, "clipStartSeconds": 1.5, "fromSeconds": 0.5,
             "untilSeconds": 9.0, "place": "box", "x": 0.95, "y": 0.05, "width": 0.3,
             "height": 0.3, "focusX": 0.5, "focusY": 0.4, "panToX": null, "panToY": null,
             "zoomFrom": null, "zoomTo": null, "key": "green", "opacity": 1, "blend": "normal",
             "fadeSeconds": 0.3},
            {"kind": "image", "assetId": 9, "clipStartSeconds": 2.0, "fromSeconds": null,
             "untilSeconds": null, "place": "full", "x": 0, "y": 0, "width": 1, "height": 1,
             "focusX": 0.5, "focusY": 0.5, "panToX": 0.7, "panToY": null, "zoomFrom": 1.0,
             "zoomTo": 1.3, "key": "blue", "opacity": 0.5, "blend": "screen", "fadeSeconds": 2},
            {"kind": "image", "assetId": 9, "fromSeconds": 1, "untilSeconds": 2, "place": "left"},
        ])
    }

    #[test]
    fn answers_keep_their_ranges_and_only_media_the_agent_may_use() {
        let layers = from_answer(Some(&answer()), 4.0, &[7], &[9]);
        assert_eq!(layers.len(), 2);
        let clip = layers[0];
        assert_eq!(
            (
                clip.kind,
                clip.clip_start_ms,
                clip.from_ms,
                clip.to_ms,
                clip.x,
                clip.key
            ),
            (Kind::Clip, 1500, 500, 4000, 700, Some(Key::Green))
        );
        let still = layers[1];
        // A blended layer is not keyed; its clip start means nothing for an image.
        assert_eq!(
            (
                still.clip_start_ms,
                still.to_ms,
                still.key,
                still.blend,
                still.opacity,
                still.fade_ms
            ),
            (0, 4000, None, Some(Blend::Screen), 50, 1000)
        );
        assert_eq!(still.zoom, Some(Zoom { from: 100, to: 130 }));
        assert!(from_answer(Some(&answer()), 4.0, &[], &[]).is_empty());
        assert_eq!(
            from_answer(Some(&for_agent(&layers)), 4.0, &[7], &[9]),
            layers
        );
        let stored = serde_json::to_value(layers).unwrap();
        assert!(stored[0].get("opacity").is_none() && stored[1].get("clip_start_ms").is_none());
    }

    #[test]
    fn boxes_and_halves_stay_inside_the_frame() {
        let layers = from_answer(Some(&answer()), 4.0, &[7], &[9]);
        assert_eq!(frame_box(&layers[0], (1080, 1920)), (756, 96, 324, 576));
        let half = Layer {
            place: Place::Right,
            ..layers[0]
        };
        assert_eq!(frame_box(&half, (641, 361)), (321, 0, 320, 361));
        let bottom = Layer {
            place: Place::Bottom,
            ..layers[0]
        };
        assert_eq!(frame_box(&bottom, (641, 361)), (0, 181, 641, 180));
    }

    #[test]
    fn every_layer_option_makes_a_graph_ffmpeg_runs() {
        let runs = |graph: &str, frame: (u32, u32)| {
            crate::quiet_command(crate::media_tools::ffmpeg())
                .args(["-v", "error", "-f", "lavfi", "-i"])
                .arg(format!(
                    "testsrc2=s=1280x720:r=30:d=1.5,scale={}:{}",
                    frame.0, frame.1
                ))
                .args(["-f", "lavfi", "-i", "testsrc=s=320x240:r=30:d=1.5"])
                .args(["-filter_complex", &format!("[0:v]null[pre];{graph}")])
                .args(["-map", "[base]", "-f", "null", "-"])
                .output()
                .map(|output| {
                    (
                        output.status.success(),
                        String::from_utf8_lossy(&output.stderr).into_owned(),
                    )
                })
        };
        if runs("[pre]null[base]", (64, 64)).is_err() {
            eprintln!("FFmpeg is unavailable; skipping the layer graph check");
            return;
        }
        let base = from_answer(Some(&answer()), 1.5, &[7], &[9])[0];
        let mut layers = Vec::new();
        for (_, place) in PLACES {
            for key in [None, Some(Key::Green), Some(Key::Blue)] {
                layers.push(Layer {
                    place,
                    key,
                    opacity: 60,
                    fade_ms: 200,
                    ..base
                });
            }
            for (_, blend) in BLENDS {
                layers.push(Layer {
                    place,
                    blend: Some(blend),
                    key: None,
                    fade_ms: 300,
                    ..base
                });
            }
        }
        let moving = Layer {
            zoom: Some(Zoom { from: 100, to: 180 }),
            pan_to_x: Some(900),
            pan_to_y: Some(100),
            from_ms: 0,
            ..base
        };
        for frame in [(360, 640), (641, 361)] {
            for layer in layers.iter().chain([&moving]) {
                let graph = graph(
                    &[*layer, moving],
                    &[(1, (320, 240)), (1, (320, 240))],
                    frame,
                    1.5,
                    ("pre", "base"),
                    "g",
                );
                let (ok, errors) = runs(&graph, frame).unwrap();
                assert!(ok, "{graph}\n{errors}");
            }
        }
    }
}
