//! Animations the agent designs as data: timed text, boxes, workspace images and clips with
//! entrance and exit motion. Arrumo validates the spec and renders it with FFmpeg at any frame size, so the same
//! animation serves low-resolution previews, final renders and library previews without running
//! agent-written code.

use crate::{IoStep, Launch};
use std::{
    error::Error,
    fmt::Write as _,
    fs, io,
    path::{Path, PathBuf},
    process::Stdio,
    thread,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    MotionKind,
    brand_fonts::{BrandKit, FontRole, FontWeight},
    motion_effects::{Atmosphere, CountUp, Tilt},
};

/// The most camera moves one clip layer has: each nests one level deeper in an FFmpeg expression,
/// which refuses nesting near 100 levels.
const MAX_ZOOM_KEYS: usize = 80;
const MAX_ZOOM: f64 = 3.0;
/// The most spotlights one clip layer has: each is an input of the run that draws the layer, and
/// one layer is drawn in one run (see `plan_runs`).
const MAX_SPOTLIGHTS: usize = 10;
/// How long a spotlight takes to dim the rest of the clip, and how dark it gets.
const SPOTLIGHT_EASE: f64 = 0.3;
const SPOTLIGHT_DIM: f64 = 0.62;
pub(crate) const MIN_SECONDS: f64 = 1.0;
pub(crate) const MAX_TEXT: usize = 240;
/// Room a fitted box leaves above and below its text, as a fraction of the frame height.
const FIT_PADDING: f64 = 0.03;
const FPS: u32 = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LayerType {
    Text,
    Box,
    Image,
    Video,
    /// A soft pool of light in the layer's colour, filling its box.
    Light,
    /// A four-point spark of light, `size` tall, centred on the layer's position.
    Spark,
    /// A small web page that draws the layer's box frame by frame; see `crate::canvas_render`.
    Canvas,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Motion {
    None,
    Fade,
    Rise,
    Drop,
    SlideLeft,
    SlideRight,
    /// Text lines rise into place from behind their baseline, one after another; other layers fade.
    Reveal,
    /// Text lines are uncovered from left to right; other layers fade.
    Wipe,
    /// Text words rise into place one after another; other layers fade.
    Words,
    /// Text appears one character at a time, as if typed; other layers fade.
    Type,
    /// Boxes grow from their left edge (wide boxes) or their bottom edge (tall ones), like bars
    /// in a chart; other layers fade.
    Grow,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Layer {
    #[serde(rename = "type")]
    pub kind: LayerType,
    pub text: Option<String>,
    pub asset_id: Option<i64>,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub size: f64,
    pub color: String,
    pub bold: bool,
    pub opacity: f64,
    pub start: f64,
    pub end: f64,
    pub enter: Motion,
    pub exit: Motion,
    /// No longer played; see [`Sound`].
    #[serde(default)]
    pub sound: Sound,
    /// A workspace sound-effect file played as the layer arrives.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound_asset_id: Option<i64>,
    /// How text lines sit inside the layer's width.
    #[serde(default, skip_serializing_if = "Align::is_center")]
    pub align: Align,
    /// Corner rounding of boxes and images, as a fraction of their shorter side (0 to 0.5).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub radius: f64,
    /// A second colour a box fades into towards its bottom-right corner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gradient_to: Option<String>,
    /// A soft shadow under a box or image.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shadow: bool,
    /// Which brand font text is set in.
    #[serde(default, skip_serializing_if = "is_body")]
    pub font: FontRole,
    /// Where a clip layer starts playing its clip, in seconds into the clip.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub clip_start: f64,
    /// Camera moves over a clip layer: the view eases from one key to the next.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub zoom: Vec<ZoomKey>,
    /// Moments when a clip layer dims all but one area of the clip.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spotlight: Vec<Spotlight>,
    /// Where a clip layer's centre travels: it eases from one key to the next.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub path: Vec<PathKey>,
    /// The colour of a text layer's `*marked*` words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent: Option<String>,
    /// A soft glow: around a text layer's marked words (or all of it), or around a box.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub glow: bool,
    /// A text layer's first number counts up from zero as it arrives.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub count: bool,
    /// How a box or image card sits in depth.
    #[serde(default, skip_serializing_if = "Tilt::is_none")]
    pub tilt: Tilt,
    /// A box that holds a text layer (by its index) grows taller when that text needs more
    /// lines, keeping its centre, so a card fits whatever a template is filled with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fit_text: Option<usize>,
    /// The page a canvas layer is drawn with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canvas: Option<CanvasCode>,
}

/// A canvas layer's page: HTML with its scripts, the renderer libraries it imports, and the
/// template values it reads from `window.arrumo.values`.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub(crate) struct CanvasCode {
    pub html: String,
    #[serde(default)]
    pub libraries: Vec<String>,
    #[serde(default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub values: serde_json::Map<String, Value>,
}

/// From `from` to `to` seconds into the animation, everything in the clip outside a rounded area
/// darkens; the area is centred on (`x`, `y`) and `width` by `height`, all fractions of the clip.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize)]
pub(crate) struct Spotlight {
    pub from: f64,
    pub to: f64,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// A place a clip layer's centre passes through: at `at` seconds into the animation it sits at
/// (`x`, `y`) as fractions of the frame.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize)]
pub(crate) struct PathKey {
    pub at: f64,
    pub x: f64,
    pub y: f64,
}

/// A point the view over a clip layer passes through: at `at` seconds into the animation it shows
/// the clip `scale` times larger, centred on (`x`, `y`) as fractions of the clip.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize)]
pub(crate) struct ZoomKey {
    pub at: f64,
    pub x: f64,
    pub y: f64,
    pub scale: f64,
}

fn is_body(role: &FontRole) -> bool {
    *role == FontRole::Body
}

fn is_zero(value: &f64) -> bool {
    *value == 0.0
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Align {
    Left,
    #[default]
    Center,
    Right,
}

impl Align {
    fn is_center(&self) -> bool {
        *self == Self::Center
    }
}

/// Built-in sounds that earlier versions synthesized with FFmpeg. Stored animations may still name
/// one, so they keep loading, but nothing plays them: sound effects come from workspace audio
/// files (`sound_asset_id`), such as those a sound-effect provider made.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Sound {
    #[default]
    None,
    Whoosh,
    Pop,
    Click,
    Chime,
    Rise,
}

/// A validated animation, stored with results and library items so it can be rendered again.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MotionSpec {
    pub title: String,
    pub kind: MotionKind,
    pub usage: String,
    pub duration_seconds: f64,
    pub background: String,
    /// A second background colour the frame fades into towards its bottom-right corner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_to: Option<String>,
    pub layers: Vec<Layer>,
    /// Light behind the layers, in `light_color`.
    #[serde(default, skip_serializing_if = "Atmosphere::is_none")]
    pub atmosphere: Atmosphere,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub light_color: Option<String>,
    /// Fine moving grain and darkened corners over the finished frame.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub film: bool,
    /// How a storyboard scene hands over to the next one.
    #[serde(
        default,
        skip_serializing_if = "crate::scene_transitions::Transition::is_none"
    )]
    pub transition: crate::scene_transitions::Transition,
    /// What a library template asks for each time it is used; text layers name them as
    /// `{{key}}` (see [`crate::motion_templates`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<crate::motion_templates::TemplateInput>,
}

/// The JSON schema agents answer with for one animation. `assets` are the image IDs it may use.
pub(crate) fn spec_schema(assets: &[i64]) -> Value {
    spec_schema_with_clips(assets, &[])
}

/// Like `spec_schema`, also offering clip layers that play the workspace videos in `clips`.
pub(crate) fn spec_schema_with_clips(images: &[i64], clips: &[i64]) -> Value {
    spec_schema_with_media(images, clips, &[])
}

/// Like `spec_schema_with_clips`, also letting layers play the workspace sound effects in `sounds`.
pub(crate) fn spec_schema_with_media(images: &[i64], clips: &[i64], sounds: &[i64]) -> Value {
    let assets: Vec<i64> = images.iter().chain(clips).copied().collect();
    let motion = json!({"enum": ["none", "fade", "rise", "drop", "slide-left", "slide-right", "reveal", "wipe", "words", "type", "grow"]});
    let unit = json!({"type": "number", "minimum": 0, "maximum": 1});
    let optional_color =
        json!({"anyOf": [{"type": "null"}, {"type": "string", "pattern": "^#[0-9A-Fa-f]{6}$"}]});
    let asset = if assets.is_empty() {
        json!({"type": "null"})
    } else {
        json!({"anyOf": [{"type": "null"}, crate::inline_schema::checked(&assets)]})
    };
    let mut layer = json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["type", "text", "assetId", "x", "y", "width", "height", "size",
            "color", "bold", "opacity", "start", "end", "enter", "exit",
            "align", "radius", "gradientTo", "shadow", "font", "accent", "glow", "count", "tilt", "fitText"],
        "properties": {
            "type": {"enum": ["text", "box", "image", "light", "spark"]},
            "text": {"type": ["string", "null"], "maxLength": MAX_TEXT},
            "assetId": asset,
            "x": unit, "y": unit, "width": unit, "height": unit,
            "size": {"type": "number", "minimum": 0.02, "maximum": 0.25},
            "color": {"type": "string", "pattern": "^#[0-9A-Fa-f]{6}$"},
            "bold": {"type": "boolean"},
            "opacity": unit,
            "start": {"type": "number", "minimum": 0},
            "end": {"type": "number", "minimum": 0},
            "enter": motion,
            "exit": motion,
            "align": {"enum": ["left", "center", "right"]},
            "radius": {"type": "number", "minimum": 0, "maximum": 0.5},
            "gradientTo": optional_color,
            "shadow": {"type": "boolean"},
            "font": {"enum": ["heading", "body"]},
            "accent": optional_color,
            "glow": {"type": "boolean"},
            "count": {"type": "boolean"},
            "tilt": {"enum": ["none", "left", "right", "back"]},
            "fitText": {"type": ["integer", "null"], "minimum": 0}
        }
    });
    if !clips.is_empty() {
        layer["properties"]["type"] =
            json!({"enum": ["text", "box", "image", "light", "spark", "video"]});
        layer["properties"]["clipStart"] = json!({"type": "number", "minimum": 0});
        layer["properties"]["zoom"] = json!({
            "type": "array",
            "maxItems": MAX_ZOOM_KEYS,
            "items": {
                "type": "object",
                "additionalProperties": false,
                "required": ["at", "x", "y", "scale"],
                "properties": {
                    "at": {"type": "number", "minimum": 0},
                    "x": unit, "y": unit,
                    "scale": {"type": "number", "minimum": 1, "maximum": MAX_ZOOM}
                }
            }
        });
        layer["properties"]["spotlight"] = json!({
            "type": "array",
            "maxItems": MAX_SPOTLIGHTS,
            "items": {
                "type": "object",
                "additionalProperties": false,
                "required": ["from", "to", "x", "y", "width", "height"],
                "properties": {
                    "from": {"type": "number", "minimum": 0},
                    "to": {"type": "number", "minimum": 0},
                    "x": unit, "y": unit, "width": unit, "height": unit
                }
            }
        });
        layer["properties"]["path"] = json!({
            "type": "array",
            "maxItems": MAX_ZOOM_KEYS,
            "items": {
                "type": "object",
                "additionalProperties": false,
                "required": ["at", "x", "y"],
                "properties": {"at": {"type": "number", "minimum": 0}, "x": unit, "y": unit}
            }
        });
        if let Some(required) = layer["required"].as_array_mut() {
            required.extend([
                json!("clipStart"),
                json!("zoom"),
                json!("spotlight"),
                json!("path"),
            ]);
        }
    }
    if let Some(canvas) = crate::canvas_render::active() {
        if let Some(kinds) = layer["properties"]["type"]["enum"].as_array_mut() {
            kinds.push(json!("canvas"));
        }
        let libraries: Vec<&str> = canvas
            .libraries
            .iter()
            .map(|library| library.id.as_str())
            .collect();
        layer["properties"]["canvas"] = json!({"anyOf": [{"type": "null"}, {
            "type": "object",
            "additionalProperties": false,
            "required": ["html", "libraries"],
            "properties": {
                "html": {"type": "string", "maxLength": crate::canvas_render::MAX_CANVAS_HTML},
                "libraries": {"type": "array", "maxItems": 16, "items": {"enum": libraries}}
            }
        }]});
        if let Some(required) = layer["required"].as_array_mut() {
            required.push(json!("canvas"));
        }
    }
    if !sounds.is_empty() {
        layer["properties"]["soundAssetId"] =
            json!({"anyOf": [{"type": "null"}, crate::inline_schema::checked(sounds)]});
        if let Some(required) = layer["required"].as_array_mut() {
            required.push(json!("soundAssetId"));
        }
    }
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["title", "kind", "usage", "durationSeconds", "background", "backgroundTo",
            "atmosphere", "lightColor", "film", "layers"],
        "properties": {
            "title": {"type": "string", "maxLength": 80},
            "kind": {"enum": ["animation", "transition"]},
            "usage": {"type": "string", "maxLength": 600},
            "durationSeconds": {"type": "number", "minimum": MIN_SECONDS},
            "background": {"type": "string", "pattern": "^#[0-9A-Fa-f]{6}$"},
            "backgroundTo": optional_color,
            "atmosphere": {"enum": ["none", "rays", "aura"]},
            "lightColor": optional_color,
            "film": {"type": "boolean"},
            "layers": {
                "type": "array",
                "minItems": 1,
                "items": layer
            }
        }
    })
}

/// How a spec is described to the agent, next to the schema.
pub(crate) const SPEC_GUIDE: &str = "An animation is a timed composition on a background colour, or a \
diagonal gradient from background to backgroundTo (null for a solid one). \
Positions are fractions of the frame: x and y place the layer's centre, width and height its size \
(for text, width is the widest a line may run before wrapping and height is ignored). Text size is a \
fraction of the frame height; 0.045 to 0.09 suits headlines and big numbers, 0.02 to 0.035 supporting \
lines and 0.014 to 0.018 small labels. Layers paint in order, so put backgrounds and light first. \
A transition (kind transition) is drawn over the join between two shots, and only its layers show \
there, never its background colour, which only fills its library preview: sweep shapes in so they \
cover the whole frame at its middle, where the shots change, and clear them by its end, so its first \
and last moments are empty. A full-frame layer hides the shots for as long as it shows. \
start and end are seconds within the animation; enter and exit choose how a layer arrives and leaves. \
Text: reveal raises each line from behind its baseline one after another and wipe uncovers lines \
from left to right, polished choices for headlines; words raises the words one after another, the \
liveliest choice for a hook or a caption; type shows the text one character at a time as if typed, \
about 32 characters a second, for calm product statements and prompts (a reveal, wipe, words or type \
exit fades). Mark a word or short \
phrase as *emphasis* in the text and it is drawn in accent (a colour, or null to keep color); glow \
adds a soft glow around the marked words, or the whole text when none is marked, best on dark \
backgrounds. count makes the first number in the text count up from zero as the layer arrives, \
written the way you wrote it, for a figure that matters. Text is set in the brand's heading or body \
font (font; a plain sans-serif when the brand has none), with no emoji, pictographs or arrows, so \
write only letters, digits and common punctuation; use the heading font for titles and big numbers. \
Boxes are rectangles with an opacity, for cards, bars, underlines, lines and lower thirds: round \
them with radius (0.08 to 0.2 of their shorter side for cards; 0.5 makes pills and circles), give \
them a subtle gradient with gradientTo, lift them with shadow, make the one active element glow in \
its colour with glow, and let bars enter with grow, which extends a wide box from its left edge and \
a tall one from its bottom edge, staggered like a chart building. Images show a workspace image by \
assetId, fitted inside their box. tilt turns a box or image card in depth: back leans its top \
away like a screen lying back, left and right turn that side away; text on top stays flat, so tilt \
cards that hold a big number or nothing to read. A light layer is a soft pool of light in its \
colour filling its box, at its opacity (0.2 to 0.5), drifting gently: put one behind the focal \
element to lift it off the background. A spark is a four-point flash of light whose size sets its \
height (0.03 to 0.06): one at most, on the moment that matters, such as the tip of a rising line \
or a number landing. atmosphere adds light behind every layer in lightColor (null uses the first \
accent): rays are soft beams from above that fade before the lower third, for dark backgrounds; \
aura is large soft pools of colour drifting slowly, for light or dark ones; none keeps the \
background plain. film adds fine moving grain, and darkened corners on dark backgrounds, for a \
filmic finish. Leave text null for boxes, images, lights and sparks, and assetId null for all but \
images; set accent null, glow, count false and tilt none where they do not apply. Keep strong contrast \
between text and what is behind it, and keep text short and inside the frame with a safe margin of \
0.06. Where soundAssetId is offered, a layer can play one of the workspace's sound effects as it \
arrives; use them sparingly, on the beats that matter, and none when the animation will sit under \
speech. For a polished look: align a column of text left (align sets where lines sit within width, so \
a left-aligned layer starts at x minus width/2), keep generous margins, one clear focal point per \
moment, a few sizes of text with a strong hierarchy, and consistent spacing between items.";

/// How canvas layers are described to the agent, added to `SPEC_GUIDE` when a canvas renderer is
/// ready.
const CANVAS_GUIDE: &str = "A canvas layer draws its box with a small web page you write in canvas.html: \
body markup with inline <style> and <script> (no <html> or <head>), for what the other layers cannot \
draw, such as 3D objects, particles, charts, generative patterns, vector animation or physics. Use \
them sparingly, as one striking element rather than for text and cards, which other layers draw more \
crisply. The page fills the layer's box and is transparent wherever it draws nothing. It has no \
network or files: load only the libraries listed in canvas.libraries, which module scripts import by \
name (import * as THREE from \"three\") and the others add as globals. window.arrumo gives width and \
height in pixels, fps, duration in seconds and values, the template values by key. Define \
window.render = (t) => { ... } to draw the frame t seconds after the layer starts; it may return a \
promise. Draw from t alone, with no state carried from frame to frame, since frames may be drawn \
in any order and at other sizes; requestAnimationFrame, performance.now and CSS or SVG animations \
also follow this clock. Assign a promise to window.arrumoReady when setup is asynchronous. Size \
everything from width and height. Brand fonts are the families brand-heading and brand-body. \
window.arrumo.theme holds the video's colours: colors (the brand palette), background, text (this \
layer's color) and accent (this layer's accent), also as the CSS variables --arrumo-background, \
--arrumo-text, --arrumo-accent and --arrumo-color-1 onwards. Draw in them unless the brief asks for \
other colours. Set text null, assetId null, and color to the main colour the page draws.";

/// What the agent reads about animations: `SPEC_GUIDE`, and canvas layers when a renderer is ready.
pub(crate) fn spec_guide() -> String {
    let Some(canvas) = crate::canvas_render::active() else {
        return SPEC_GUIDE.to_owned();
    };
    let mut guide = format!("{SPEC_GUIDE} {CANVAS_GUIDE}");
    if !canvas.libraries.is_empty() {
        guide.push_str(" Libraries:");
        for library in &canvas.libraries {
            write!(
                guide,
                " {} ({}): {};",
                library.id,
                if library.module { "module" } else { "global" },
                library.description
            )
            .ok();
        }
    }
    write!(guide, "\n\n{}", canvas.guide.trim()).ok();
    guide
}

/// How clip layers are described to the agent, added to `SPEC_GUIDE` when it may use them.
pub(crate) const CLIP_GUIDE: &str = "Video layers play a workspace clip (assetId) fitted inside their box, \
starting clipStart seconds into the clip and playing for the layer's span; if the clip runs out, its last \
frame holds. Use them for screen recordings and product footage: float the clip on the background with a \
radius of about 0.03 and a shadow, and keep it large (width 0.7 to 0.9) so the interface stays readable. \
When the same clip plays in consecutive scenes, start each where the previous one stopped, so no moment \
repeats. Most clips need no camera move at all. To point at a control, a panel or text the narration \
talks about, use a spotlight: from and to are seconds of the animation, and x, y, width and height place \
a rounded area as fractions of the clip (x and y its centre) that stays bright while the rest of the clip \
dims. Make the area a little larger than its subject, start it a moment before the narration names it \
and keep it at least a second and a half. A spotlight marks a fixed place on the screen, so end it before \
the clip scrolls or changes page and start the next one after the movement, at least 0.6 s later: \
spotlights closer than that are joined into one handover. zoom moves the camera over the clip, cropping it inside its \
box: each key says at which second of the animation the view is scale times larger (1 to 3) and centred \
on x and y as fractions of the clip; the view eases from key to key. Keep zoom for text too small to read \
at full size, at most once or twice in a video, and ease back out; an empty list keeps the whole clip in \
view. Each clip's notes say what happens at which second and where, so pick clipStart, spotlights and \
zoom keys from them. Set text null, and color to the background's colour; it only shows under the clip's \
rounded corners. path moves the whole clip layer across the frame: each key says at which second of \
the animation its centre sits at x and y, as fractions of the frame, and it eases from key to key. Use it \
to carry one element into its next place without a cut, such as a logo that settles higher as a title \
appears beneath it; an empty list keeps the layer where x and y put it.";

fn hex_color(value: &str) -> Option<String> {
    let digits = value.strip_prefix('#')?;
    (digits.len() == 6 && digits.chars().all(|c| c.is_ascii_hexdigit()))
        .then(|| format!("0x{}", digits.to_ascii_uppercase()))
}

impl MotionSpec {
    /// Lengthens the spec to at least `seconds`, keeping layers that lasted to the end on screen.
    pub(crate) fn extend_to(&mut self, seconds: f64) {
        if seconds <= self.duration_seconds {
            return;
        }
        let previous = self.duration_seconds;
        for layer in &mut self.layers {
            if layer.end >= previous - 0.05 {
                layer.end = seconds;
            }
        }
        self.duration_seconds = seconds;
    }
}

/// Pictographs, arrows and other symbols the text font cannot draw.
fn undrawable(c: char) -> bool {
    matches!(u32::from(c), 0x2190..=0x21FF | 0x2300..=0x23FF | 0x2460..=0x27BF | 0x2900..=0x2BFF
        | 0xFE00..=0xFE0F | 0x1F000..)
        || c == '\u{200D}'
}

pub(crate) fn clean_text(value: &str, limit: usize) -> String {
    let kept: String = value
        .chars()
        .filter(|c| (!c.is_control() || *c == '\n') && !undrawable(*c))
        .take(limit)
        .collect();
    kept.lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_owned()
}

impl MotionSpec {
    /// Reads an agent's answer, clamping numbers into range and rejecting what cannot be drawn.
    /// `image_allowed` says whether an asset ID is a usable workspace image.
    pub(crate) fn from_answer(
        answer: &Value,
        image_allowed: impl Fn(i64) -> bool,
    ) -> Result<Self, &'static str> {
        Self::from_answer_with_clips(answer, image_allowed, |_| false)
    }

    /// Like `from_answer_with_clips`, also keeping layer sound effects that `sound_allowed` approves.
    pub(crate) fn from_answer_with_media(
        answer: &Value,
        image_allowed: impl Fn(i64) -> bool,
        clip_allowed: impl Fn(i64) -> bool,
        sound_allowed: impl Fn(i64) -> bool,
    ) -> Result<Self, &'static str> {
        Self::read_answer(answer, image_allowed, clip_allowed, sound_allowed)
    }

    /// Like `from_answer_with_media`, for a design Arrumo saved, such as a template filled for one
    /// use: canvas layers keep the values filled into them, where an agent's answer brings none.
    pub(crate) fn from_saved_with_media(
        saved: &Value,
        image_allowed: impl Fn(i64) -> bool,
        clip_allowed: impl Fn(i64) -> bool,
        sound_allowed: impl Fn(i64) -> bool,
    ) -> Result<Self, &'static str> {
        Self::read(saved, image_allowed, clip_allowed, sound_allowed, true)
    }

    /// Like `from_answer`, also accepting clip layers whose asset ID `clip_allowed` approves.
    pub(crate) fn from_answer_with_clips(
        answer: &Value,
        image_allowed: impl Fn(i64) -> bool,
        clip_allowed: impl Fn(i64) -> bool,
    ) -> Result<Self, &'static str> {
        Self::read_answer(answer, image_allowed, clip_allowed, |_| false)
    }

    fn read_answer(
        answer: &Value,
        image_allowed: impl Fn(i64) -> bool,
        clip_allowed: impl Fn(i64) -> bool,
        sound_allowed: impl Fn(i64) -> bool,
    ) -> Result<Self, &'static str> {
        Self::read(answer, image_allowed, clip_allowed, sound_allowed, false)
    }

    fn read(
        answer: &Value,
        image_allowed: impl Fn(i64) -> bool,
        clip_allowed: impl Fn(i64) -> bool,
        sound_allowed: impl Fn(i64) -> bool,
        filled: bool,
    ) -> Result<Self, &'static str> {
        let invalid = "The agent's animation did not follow the expected structure";
        let mut spec: MotionSpec =
            serde_json::from_value(answer.clone()).map_err(crate::refused(invalid))?;
        spec.title = clean_text(&spec.title, 80);
        spec.usage = clean_text(&spec.usage, 600);
        if spec.title.is_empty() {
            spec.title = "Animation".into();
        }
        if !spec.duration_seconds.is_finite() {
            return Err(invalid);
        }
        spec.duration_seconds = spec.duration_seconds.max(MIN_SECONDS);
        hex_color(&spec.background).ok_or(invalid)?;
        spec.background_to = spec
            .background_to
            .filter(|color| hex_color(color).is_some());
        spec.light_color = spec.light_color.filter(|color| hex_color(color).is_some());
        let duration = spec.duration_seconds;
        let check = |layer: &mut Layer| -> bool {
            layer.sound_asset_id = layer.sound_asset_id.filter(|id| sound_allowed(*id));
            layer.sound = Sound::None;
            let unit = |value: f64| {
                if value.is_finite() {
                    value.clamp(0.0, 1.0)
                } else {
                    0.5
                }
            };
            layer.x = unit(layer.x);
            layer.y = unit(layer.y);
            // Text needs room to wrap; boxes and images may be hairlines.
            let least = if layer.kind == LayerType::Text {
                0.02
            } else {
                0.001
            };
            layer.width = unit(layer.width).max(least);
            layer.height = unit(layer.height).max(least.min(0.005));
            layer.opacity = unit(layer.opacity);
            layer.size = if layer.size.is_finite() {
                layer.size.clamp(0.02, 0.25)
            } else {
                0.06
            };
            layer.start = if layer.start.is_finite() {
                layer.start.clamp(0.0, duration)
            } else {
                0.0
            };
            layer.end = if layer.end.is_finite() {
                layer.end.clamp(0.0, duration)
            } else {
                duration
            };
            layer.radius = if layer.radius.is_finite() {
                layer.radius.clamp(0.0, 0.5)
            } else {
                0.0
            };
            layer.gradient_to = layer
                .gradient_to
                .take()
                .filter(|color| layer.kind == LayerType::Box && hex_color(color).is_some());
            layer.accent = layer
                .accent
                .take()
                .filter(|color| layer.kind == LayerType::Text && hex_color(color).is_some());
            layer.glow &= matches!(layer.kind, LayerType::Text | LayerType::Box);
            layer.count &= layer.kind == LayerType::Text;
            if !matches!(layer.kind, LayerType::Box | LayerType::Image) {
                layer.tilt = Tilt::None;
            }
            if matches!(
                layer.kind,
                LayerType::Text | LayerType::Light | LayerType::Spark | LayerType::Canvas
            ) {
                layer.radius = 0.0;
                layer.shadow = false;
            }
            // Word, type and grow entrances belong to text and boxes; elsewhere they fade.
            let enters = match layer.enter {
                Motion::Words | Motion::Type => layer.kind == LayerType::Text,
                Motion::Grow => layer.kind == LayerType::Box,
                _ => true,
            };
            if !enters {
                layer.enter = Motion::Fade;
            }
            if matches!(layer.exit, Motion::Words | Motion::Type | Motion::Grow) {
                layer.exit = Motion::Fade;
            }
            if layer.kind == LayerType::Video {
                layer.clip_start = if layer.clip_start.is_finite() {
                    layer.clip_start.clamp(0.0, 3600.0)
                } else {
                    0.0
                };
                layer.zoom.retain(|key| {
                    [key.at, key.x, key.y, key.scale]
                        .iter()
                        .all(|value| value.is_finite())
                });
                layer.zoom.truncate(MAX_ZOOM_KEYS);
                for key in &mut layer.zoom {
                    key.at = key.at.clamp(0.0, duration);
                    key.x = key.x.clamp(0.0, 1.0);
                    key.y = key.y.clamp(0.0, 1.0);
                    key.scale = key.scale.clamp(1.0, MAX_ZOOM);
                }
                layer.zoom.sort_by(|a, b| a.at.total_cmp(&b.at));
                layer
                    .path
                    .retain(|key| [key.at, key.x, key.y].iter().all(|value| value.is_finite()));
                layer.path.truncate(MAX_ZOOM_KEYS);
                for key in &mut layer.path {
                    key.at = key.at.clamp(0.0, duration);
                    key.x = key.x.clamp(0.0, 1.0);
                    key.y = key.y.clamp(0.0, 1.0);
                }
                layer.path.sort_by(|a, b| a.at.total_cmp(&b.at));
                layer.spotlight.retain_mut(|light| {
                    let values = [
                        light.from,
                        light.to,
                        light.x,
                        light.y,
                        light.width,
                        light.height,
                    ];
                    if !values.iter().all(|value| value.is_finite()) {
                        return false;
                    }
                    light.from = light.from.clamp(0.0, duration);
                    light.to = light.to.clamp(0.0, duration);
                    light.x = light.x.clamp(0.0, 1.0);
                    light.y = light.y.clamp(0.0, 1.0);
                    light.width = light.width.clamp(0.02, 1.0);
                    light.height = light.height.clamp(0.02, 1.0);
                    light.to - light.from >= 2.0 * SPOTLIGHT_EASE
                });
                layer.spotlight.truncate(MAX_SPOTLIGHTS);
                layer.spotlight.sort_by(|a, b| a.from.total_cmp(&b.from));
                // A spotlight that follows soon after another takes over from it without the
                // clip brightening in between.
                for next in 1..layer.spotlight.len() {
                    let from = layer.spotlight[next].from;
                    let previous = &mut layer.spotlight[next - 1];
                    if from - previous.to < 2.0 * SPOTLIGHT_EASE {
                        previous.to = previous.to.max(from + SPOTLIGHT_EASE).min(duration);
                    }
                }
            } else {
                layer.clip_start = 0.0;
                layer.zoom.clear();
                layer.spotlight.clear();
                layer.path.clear();
            }
            if layer.kind != LayerType::Canvas {
                layer.canvas = None;
            }
            if layer.end - layer.start < 0.1 || hex_color(&layer.color).is_none() {
                return false;
            }
            match layer.kind {
                LayerType::Text => {
                    let text = layer.text.as_deref().map(|text| clean_text(text, MAX_TEXT));
                    layer.text = text.filter(|text| !text.is_empty());
                    layer.asset_id = None;
                    layer.text.is_some()
                }
                LayerType::Box | LayerType::Light | LayerType::Spark => {
                    layer.text = None;
                    layer.asset_id = None;
                    layer.opacity > 0.0
                }
                LayerType::Image => {
                    layer.text = None;
                    layer.asset_id.is_some_and(&image_allowed)
                }
                LayerType::Video => {
                    layer.text = None;
                    layer.asset_id.is_some_and(&clip_allowed)
                }
                LayerType::Canvas => {
                    layer.text = None;
                    layer.asset_id = None;
                    let runtime = crate::canvas_render::active();
                    match (&mut layer.canvas, runtime) {
                        (Some(canvas), Some(runtime)) => {
                            if filled {
                                canvas.values.retain(|_, value| {
                                    value
                                        .as_str()
                                        .is_some_and(|text| text.chars().count() <= MAX_TEXT)
                                });
                            } else {
                                canvas.values.clear();
                            }
                            canvas.libraries.retain(|id| {
                                runtime.libraries.iter().any(|library| &library.id == id)
                            });
                            canvas.libraries.dedup();
                            !canvas.html.trim().is_empty()
                                && canvas.html.len() <= crate::canvas_render::MAX_CANVAS_HTML
                        }
                        _ => false,
                    }
                }
            }
        };
        let mut kept = Vec::with_capacity(spec.layers.len());
        spec.layers.retain_mut(|layer| {
            let keep = check(layer);
            kept.push(keep);
            keep
        });
        // Layers dropped above shift the indices boxes fit to.
        let position = |original: usize| {
            kept.get(original)
                .copied()
                .unwrap_or(false)
                .then(|| kept[..original].iter().filter(|keep| **keep).count())
        };
        let kinds: Vec<LayerType> = spec.layers.iter().map(|layer| layer.kind).collect();
        for layer in &mut spec.layers {
            layer.fit_text = layer
                .fit_text
                .and_then(position)
                .filter(|&index| layer.kind == LayerType::Box && kinds[index] == LayerType::Text);
        }
        if spec.layers.is_empty() {
            return Err("The agent's animation has nothing to show");
        }
        crate::motion_templates::clean_inputs(&mut spec);
        Ok(spec)
    }
}

/// Wraps text into lines that fit `columns` characters, breaking long words.
fn wrap(text: &str, columns: usize) -> String {
    let columns = columns.max(4);
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let mut line = String::new();
        for word in paragraph.split_whitespace() {
            let mut word = word.to_owned();
            while word.chars().count() > columns {
                if !line.is_empty() {
                    lines.push(std::mem::take(&mut line));
                }
                let head: String = word.chars().take(columns).collect();
                word = word.chars().skip(columns).collect();
                lines.push(head);
            }
            if !line.is_empty() && line.chars().count() + 1 + word.chars().count() > columns {
                lines.push(std::mem::take(&mut line));
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(&word);
        }
        lines.push(line);
    }
    lines.join("\n")
}

/// A font file read for layout, so lines wrap by their real width in the font FFmpeg draws.
struct TextFont(Vec<u8>);

impl TextFont {
    fn load(path: &Path) -> Option<Self> {
        let data = fs::read(path).ok()?;
        ttf_parser::Face::parse(&data, 0).ok()?;
        Some(Self(data))
    }

    fn face(&self) -> ttf_parser::Face<'_> {
        ttf_parser::Face::parse(&self.0, 0).expect("checked when loaded")
    }

    /// The width of `text` at `px`, from the font's advances. Characters the font lacks count
    /// as wide as its widest letter, so they never overflow.
    fn width(&self, text: &str, px: f64) -> f64 {
        let face = self.face();
        let fallback = face
            .glyph_index('W')
            .and_then(|glyph| face.glyph_hor_advance(glyph))
            .unwrap_or(face.units_per_em());
        let units: f64 = text
            .chars()
            .map(|ch| {
                f64::from(
                    face.glyph_index(ch)
                        .and_then(|glyph| face.glyph_hor_advance(glyph))
                        .unwrap_or(fallback),
                )
            })
            .sum();
        units / f64::from(face.units_per_em()) * px
    }

    /// The height FFmpeg gives a line at `px` when lines align to the font's metrics.
    fn line_box(&self, px: f64) -> f64 {
        let face = self.face();
        f64::from(face.ascender() - face.descender()) / f64::from(face.units_per_em()) * px
    }
}

/// Wraps `text` so no line is wider than `max` by `measure`, breaking inside a word only when
/// the word alone is wider.
fn wrap_measured(text: &str, max: f64, measure: impl Fn(&str) -> f64) -> String {
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let mut line = String::new();
        for word in paragraph.split_whitespace() {
            let candidate = if line.is_empty() {
                word.to_owned()
            } else {
                format!("{line} {word}")
            };
            if measure(&candidate) <= max {
                line = candidate;
                continue;
            }
            if !line.is_empty() {
                lines.push(std::mem::take(&mut line));
            }
            for ch in word.chars() {
                line.push(ch);
                if measure(&line) > max && line.chars().count() > 1 {
                    line.pop();
                    lines.push(std::mem::replace(&mut line, ch.to_string()));
                }
            }
        }
        lines.push(line);
    }
    lines.join("\n")
}

/// Seconds between the entrances of a text layer's lines in a reveal or wipe.
const LINE_STAGGER: f64 = 0.09;

/// Part of a line drawn in one colour: its text file, colour and where it starts, as a drawtext x
/// expression in frame pixels.
struct LinePiece<'a> {
    file: &'a str,
    color: &'a str,
    anchor: String,
}

/// One line of text drawn on its own transparent strip, so a reveal or wipe can mask it.
struct MaskedLine<'a> {
    font: &'a str,
    pieces: Vec<LinePiece<'a>>,
    font_px: f64,
    line_height: f64,
    /// How far below the line's top the font's metric box starts.
    inset: f64,
    width: f64,
    /// The layer's left edge and width in pixels, which a wipe sweeps across.
    left: f64,
    span: f64,
    start: f64,
    /// How long the strip lasts, in seconds of the base video.
    length: f64,
}

impl MaskedLine<'_> {
    /// Appends filters that draw this line over `[input]` as `[output]`, its strip `strip` pixels
    /// down from `top`.
    #[allow(clippy::too_many_arguments)]
    fn draw(
        &self,
        layer: &Layer,
        strip: &str,
        input: &str,
        output: &str,
        top: f64,
        enable: &str,
        graph: &mut String,
    ) {
        let font = self.font;
        let font_px = self.font_px;
        let pad = (self.line_height * 0.2).round();
        let strip_h = ((self.line_height + pad * 2.0) / 2.0).ceil() * 2.0;
        let strip_w = (self.width / 2.0).ceil() * 2.0;
        let ease = ((layer.end - layer.start).max(0.1) / 3.0).min(0.7);
        let progress = format!("(1-pow(1-clip((t-{:.3})/{ease:.3},0,1),3))", self.start);
        let fade_out = if layer.exit == Motion::None {
            "1".to_owned()
        } else {
            let exit = ((layer.end - layer.start).max(0.1) / 3.0).min(0.6);
            format!("(1-pow(clip((t-{:.3})/{exit:.3},0,1),3))", layer.end - exit)
        };
        let rest = pad + self.inset;
        let (y, mask) = match layer.enter {
            Motion::Reveal => (
                format!("{rest:.2}+{:.2}*(1-{progress})", self.line_height * 1.1),
                String::new(),
            ),
            // The uncovered edge sweeps across the layer with a soft edge; once it has passed,
            // the mask is switched off.
            _ => {
                let (from, across) = (self.left - font_px, self.span + font_px * 2.0);
                // geq names the time T.
                let progress = progress.replace("(t-", "(T-");
                (
                    format!("{rest:.2}"),
                    format!(
                        ",geq=r='r(X,Y)':g='g(X,Y)':b='b(X,Y)':\
                         a='alpha(X,Y)*clip(({from:.2}+{across:.2}*{progress}-X)/{font_px:.2},0,1)':\
                         enable='lte(t,{:.3})'",
                        self.start + ease + 0.05
                    ),
                )
            }
        };
        let texts: String = self
            .pieces
            .iter()
            .map(|piece| {
                format!(
                    ",drawtext=fontfile={font}:textfile={}:expansion=none:y_align=font:fontsize={font_px:.0}:\
                     fontcolor={}:alpha='{fade_out}':x='{}':y='{y}'",
                    piece.file, piece.color, piece.anchor
                )
            })
            .collect();
        write!(
            graph,
            "color=c=black@0:s={strip_w:.0}x{strip_h:.0}:r={FPS}:d={length:.3},format=rgba\
             {texts}{mask}[{strip}];\
             [{input}][{strip}]overlay=x=0:y={:.2}:enable='{enable}':format=auto[{output}];",
            top - pad,
            length = self.length,
        )
        .ok();
    }
}

/// FFmpeg expressions for a layer's entrance and exit: (alpha, x offset, y offset) in pixels.
fn motion_expressions(layer: &Layer, width: u32, height: u32) -> (String, String, String) {
    let span = (layer.end - layer.start).max(0.1);
    let ease = (span / 3.0).min(0.6);
    let (start, end) = (layer.start, layer.end);
    let enter = format!("(1-pow(1-clip((t-{start:.3})/{ease:.3},0,1),3))");
    let exit = format!("pow(clip((t-{:.3})/{ease:.3},0,1),3)", end - ease);
    let mut alpha = String::from("1");
    if layer.enter != Motion::None {
        alpha = enter.clone();
    }
    if layer.exit != Motion::None {
        alpha = format!("{alpha}*(1-{exit})");
    }
    let (dx, dy) = (f64::from(width) * 0.08, f64::from(height) * 0.06);
    let offset = |motion: Motion, progress: &str, arriving: bool| -> (String, String) {
        let amount = if arriving {
            format!("(1-{progress})")
        } else {
            progress.to_owned()
        };
        // Arrivals move towards the resting place; exits continue in the same direction.
        let sign = if arriving { 1.0 } else { -1.0 };
        match motion {
            Motion::Rise => ("0".into(), format!("{:.2}*{amount}", sign * dy)),
            Motion::Drop => ("0".into(), format!("{:.2}*{amount}", -sign * dy)),
            Motion::SlideLeft => (format!("{:.2}*{amount}", sign * dx), "0".into()),
            Motion::SlideRight => (format!("{:.2}*{amount}", -sign * dx), "0".into()),
            Motion::None
            | Motion::Fade
            | Motion::Reveal
            | Motion::Wipe
            | Motion::Words
            | Motion::Type
            | Motion::Grow => ("0".into(), "0".into()),
        }
    };
    let (enter_x, enter_y) = offset(layer.enter, &enter, true);
    let (exit_x, exit_y) = offset(layer.exit, &exit, false);
    (
        alpha,
        format!("({enter_x})+({exit_x})"),
        format!("({enter_y})+({exit_y})"),
    )
}

/// Copies the fonts drawtext uses into the job directory as `font-<role>-<weight>`, so filter
/// arguments need no path escaping: the brand's files where there are some, else the system font.
pub(crate) fn ensure_fonts(directory: &Path, fonts: &BrandKit) -> io::Result<()> {
    for role in [FontRole::Heading, FontRole::Body] {
        for weight in [FontWeight::Regular, FontWeight::Bold] {
            let source = match fonts.file(role, weight) {
                Some(path) => path.to_path_buf(),
                None => system_font(weight.as_str()).ok_or_else(|| {
                    io::Error::other("No system font was found for animation text")
                })?,
            };
            let copy = directory.join(font_name(role, weight));
            // Another part may be reading the copy already; it holds the same font.
            if fs::metadata(&copy)
                .is_ok_and(|kept| fs::metadata(&source).is_ok_and(|font| font.len() == kept.len()))
            {
                continue;
            }
            static STAGED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let staged = directory.join(format!(
                "{}.{}-{}.part",
                font_name(role, weight),
                std::process::id(),
                STAGED.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            fs::copy(&source, &staged).io_step("Copying a font for animation text")?;
            if fs::rename(&staged, &copy).is_err() && !copy.exists() {
                return Err(io::Error::other("Could not copy a font for animation text"));
            }
            let _ = fs::remove_file(&staged);
        }
    }
    Ok(())
}

pub(crate) fn font_name(role: FontRole, weight: FontWeight) -> String {
    format!("font-{}-{}", role.as_str(), weight.as_str())
}

fn system_font(weight: &str) -> Option<PathBuf> {
    if let Ok(output) = crate::quiet_command("fc-match")
        .args(["-f", "%{file}", &format!("sans-serif:weight={weight}")])
        .launch_output()
        && output.status.success()
    {
        let path = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
        if path.is_file() {
            return Some(path);
        }
    }
    let candidates: &[&str] = if weight == "bold" {
        &[
            "C:\\Windows\\Fonts\\segoeuib.ttf",
            "C:\\Windows\\Fonts\\arialbd.ttf",
            "/System/Library/Fonts/Supplemental/Arial Bold.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
        ]
    } else {
        &[
            "C:\\Windows\\Fonts\\segoeui.ttf",
            "C:\\Windows\\Fonts\\arial.ttf",
            "/System/Library/Fonts/Supplemental/Arial.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        ]
    };
    candidates
        .iter()
        .map(PathBuf::from)
        .find(|path| path.is_file())
}

/// Where layers are drawn: a frame size, the job directory for text files, a label prefix that
/// keeps several animations in one graph apart, and when the animation starts on the base video.
struct LayerTarget<'a> {
    width: u32,
    height: u32,
    directory: &'a Path,
    prefix: &'a str,
    shift: f64,
    /// How long image and box sources last, in seconds of the base video.
    length: f64,
    fonts: &'a BrandKit,
    /// The layers this run draws; the rest are drawn by other runs (see `layer_passes`).
    layers: std::ops::Range<usize>,
}

impl LayerTarget<'_> {
    /// Wraps a text layer's words the way it is drawn: by the real width of its font when the
    /// font file is there, else by an average letter width.
    fn wrap_text(
        &self,
        layer: &Layer,
        text: &str,
        font_px: f64,
        weight: FontWeight,
    ) -> (String, Option<TextFont>) {
        let frame_w = f64::from(self.width);
        let measured = TextFont::load(&self.directory.join(font_name(layer.font, weight)));
        let wrapped = match &measured {
            Some(face) => wrap_measured(text, layer.width * frame_w, |line| {
                face.width(line, font_px)
            }),
            None => {
                let advance = self.fonts.advance(layer.font, weight);
                wrap(
                    text,
                    (layer.width * frame_w / (font_px * advance)).floor() as usize,
                )
            }
        };
        (wrapped, measured)
    }

    /// The heights boxes take to hold the text they fit (see [`Layer::fit_text`]), as fractions
    /// of the frame; `None` keeps a layer as designed.
    fn fitted_heights(&self, spec: &MotionSpec) -> Vec<Option<f64>> {
        let frame_h = f64::from(self.height);
        spec.layers
            .iter()
            .map(|layer| {
                let text = spec.layers.get(layer.fit_text?)?;
                if layer.kind != LayerType::Box || text.kind != LayerType::Text {
                    return None;
                }
                let font_px = (text.size * frame_h).round().max(8.0);
                let weight = if text.bold {
                    FontWeight::Bold
                } else {
                    FontWeight::Regular
                };
                let (plain, _) =
                    crate::motion_effects::parse_emphasis(text.text.as_deref().unwrap_or_default());
                let (wrapped, _) = self.wrap_text(text, &plain, font_px, weight);
                let lines = wrapped.lines().count().max(1) as f64;
                let needed = (lines * font_px * 1.25 + FIT_PADDING * 2.0 * frame_h) / frame_h;
                Some(layer.height.max(needed).min(1.0))
            })
            .collect()
    }

    /// Appends the filters that draw `spec`'s layers over the `base` stream to `graph`, adding any
    /// image inputs to `args` from input index `first_input`, and returns the final stream label.
    fn draw(
        &self,
        spec: &MotionSpec,
        base: &str,
        first_input: usize,
        graph: &mut String,
        args: &mut Vec<String>,
        images: &dyn Fn(i64) -> Option<PathBuf>,
    ) -> io::Result<String> {
        let (width, height, directory, prefix, duration) = (
            self.width,
            self.height,
            self.directory,
            self.prefix,
            self.length,
        );
        let mut current = base.to_owned();
        let mut next_input = first_input;
        let (frame_w, frame_h) = (f64::from(width), f64::from(height));
        // A template drawn without values shows its defaults, never its placeholders.
        let filled;
        let spec = if spec.inputs.is_empty() {
            spec
        } else {
            filled = spec.with_defaults();
            &filled
        };
        let fitted = self.fitted_heights(spec);
        for (index, layer) in spec.layers.iter().enumerate() {
            if !self.layers.contains(&index) {
                continue;
            }
            let mut layer = layer.clone();
            if let Some(height) = fitted[index] {
                layer.height = height;
            }
            layer.start += self.shift;
            layer.end += self.shift;
            let layer = &layer;
            let (alpha, dx, dy) = motion_expressions(layer, width, height);
            let enable = format!("between(t,{:.3},{:.3})", layer.start, layer.end);
            let color = hex_color(&layer.color).ok_or_else(|| io::Error::other("Bad colour"))?;
            let label = format!("{prefix}v{index}");
            match layer.kind {
                LayerType::Text => {
                    let font_px = (layer.size * frame_h).round().max(8.0);
                    let weight = if layer.bold {
                        FontWeight::Bold
                    } else {
                        FontWeight::Regular
                    };
                    let font = font_name(layer.font, weight);
                    let (text, marked) = crate::motion_effects::parse_emphasis(
                        layer.text.as_deref().unwrap_or_default(),
                    );
                    let text = text.as_str();
                    let (wrapped, measured) = self.wrap_text(layer, text, font_px, weight);
                    // FFmpeg 8's drawtext draws a missing-glyph box at each line break, so
                    // every line is its own centred drawtext.
                    let lines: Vec<&str> = wrapped.lines().collect();
                    let line_height = font_px * 1.25;
                    // Lines align to the font's metrics, so every line shares a baseline whatever
                    // letters it holds; the metric box sits centred in its line.
                    let inset = measured.as_ref().map_or(font_px * 0.1, |face| {
                        (line_height - face.line_box(font_px)) / 2.0
                    });
                    let top = layer.y * frame_h - line_height * lines.len() as f64 / 2.0;
                    let anchor = match layer.align {
                        Align::Left => format!("{:.2}", (layer.x - layer.width / 2.0) * frame_w),
                        Align::Center => format!("{:.2}-text_w/2", layer.x * frame_w),
                        Align::Right => {
                            format!("{:.2}-text_w", (layer.x + layer.width / 2.0) * frame_w)
                        }
                    };
                    let masked = matches!(layer.enter, Motion::Reveal | Motion::Wipe);
                    let rich = marked.contains(&true)
                        || layer.enter == Motion::Words
                        || layer.enter == Motion::Type
                        || layer.glow
                        || layer.count;
                    if let (true, Some(face)) = (rich, &measured) {
                        let rich_text = RichText {
                            index,
                            font: &font,
                            face,
                            font_px,
                            line_height,
                            inset,
                            top,
                            lines: &lines,
                            marked: &marked,
                            color: &color,
                            enable: &enable,
                        };
                        current =
                            self.draw_rich_text(layer, &rich_text, &current, &label, graph)?;
                        continue;
                    }
                    let mut line_input = current.clone();
                    for (number, line) in lines.iter().enumerate() {
                        let file = format!("{prefix}text-{index}-{number}.txt");
                        fs::write(directory.join(&file), line).io_step("Writing animation text")?;
                        if masked {
                            let output = if number + 1 == lines.len() {
                                label.clone()
                            } else {
                                format!("{label}l{number}")
                            };
                            let line_top = top + line_height * number as f64;
                            let masked_line = MaskedLine {
                                font: &font,
                                pieces: vec![LinePiece {
                                    file: &file,
                                    color: &color,
                                    anchor: anchor.clone(),
                                }],
                                font_px,
                                line_height,
                                inset,
                                width: frame_w,
                                left: (layer.x - layer.width / 2.0) * frame_w,
                                span: layer.width * frame_w,
                                start: layer.start + LINE_STAGGER * number as f64,
                                length: duration,
                            };
                            masked_line.draw(
                                layer,
                                &format!("{label}c{number}"),
                                &line_input,
                                &output,
                                line_top,
                                &enable,
                                graph,
                            );
                            line_input = output;
                            continue;
                        }
                        let output = if number + 1 == lines.len() {
                            label.clone()
                        } else {
                            format!("{label}l{number}")
                        };
                        write!(
                            graph,
                            "[{line_input}]drawtext=fontfile={font}:textfile={file}:expansion=none:y_align=font:\
                         fontsize={font_px:.0}:fontcolor={color}:\
                         alpha='{alpha}':x='{anchor}+{dx}':y='{:.2}+{dy}':\
                         enable='{enable}'[{output}];",
                            top + line_height * number as f64 + inset,
                        )
                        .ok();
                        line_input = output;
                    }
                    if lines.is_empty() {
                        write!(graph, "[{current}]null[{label}];").ok();
                    }
                }
                LayerType::Box | LayerType::Image => {
                    let box_w = ((layer.width * frame_w).round() as u32).max(2);
                    let box_h = ((layer.height * frame_h).round() as u32).max(2);
                    let source = format!("{prefix}s{index}");
                    let shaped = layer.kind == LayerType::Box
                        || layer.radius > 0.0
                        || layer.shadow
                        || layer.glow
                        || !layer.tilt.is_none();
                    let path = if layer.kind == LayerType::Image {
                        Some(
                            layer
                                .asset_id
                                .and_then(images)
                                .ok_or_else(|| io::Error::other("An animation image is missing"))?,
                        )
                    } else {
                        None
                    };
                    let input = if shaped {
                        let file = format!("{prefix}shape-{index}.png");
                        let fill = match &path {
                            Some(path) => Fill::Image(path),
                            None => Fill::Color {
                                from: &layer.color,
                                to: layer.gradient_to.as_deref(),
                            },
                        };
                        let shape = Shape {
                            width: box_w,
                            height: box_h,
                            radius: layer.radius,
                            opacity: layer.opacity,
                            shadow: layer.shadow.then_some(frame_h.min(frame_w)),
                            glow: layer.glow.then_some(frame_h.min(frame_w)),
                            tilt: layer.tilt,
                        };
                        shape_png(directory, &file, &fill, &shape)?;
                        file
                    } else {
                        path.unwrap_or_default().to_string_lossy().into_owned()
                    };
                    args.extend(["-loop", "1", "-framerate", "30", "-t"].map(String::from));
                    args.push(format!("{duration:.3}"));
                    args.push("-i".into());
                    args.push(input);
                    if shaped {
                        write!(graph, "[{next_input}:v]format=rgba[{source}];").ok();
                    } else {
                        write!(
                            graph,
                            "[{next_input}:v]scale={box_w}:{box_h}:force_original_aspect_ratio=decrease,\
                             format=rgba,colorchannelmixer=aa={:.3}[{source}];",
                            layer.opacity
                        )
                        .ok();
                    }
                    next_input += 1;
                    // Overlay alpha cannot follow an expression, so fade the layer itself.
                    let faded = format!("{prefix}f{index}");
                    let span = (layer.end - layer.start).max(0.1);
                    let ease = (span / 3.0).min(0.6);
                    let mut fades = Vec::new();
                    if layer.enter == Motion::Grow {
                        // The box is uncovered from its left or bottom edge with a soft front.
                        let grow = (span * 0.6).min(0.9);
                        let progress =
                            format!("(1-pow(2,-10*clip((T-{:.3})/{grow:.3},0,1)))", layer.start);
                        let front = if box_w >= box_h {
                            format!("clip((W*{progress}-X)/3+0.5,0,1)")
                        } else {
                            format!("clip((Y-H*(1-{progress}))/3+0.5,0,1)")
                        };
                        fades.push(format!(
                            "geq=r='r(X,Y)':g='g(X,Y)':b='b(X,Y)':a='alpha(X,Y)*{front}':\
                             enable='lte(t,{:.3})'",
                            layer.start + grow + 0.05
                        ));
                    } else if layer.enter != Motion::None {
                        fades.push(format!(
                            "fade=t=in:st={:.3}:d={ease:.3}:alpha=1",
                            layer.start
                        ));
                    }
                    if layer.exit != Motion::None {
                        fades.push(format!(
                            "fade=t=out:st={:.3}:d={ease:.3}:alpha=1",
                            layer.end - ease
                        ));
                    }
                    if fades.is_empty() {
                        fades.push("null".into());
                    }
                    write!(graph, "[{source}]{}[{faded}];", fades.join(",")).ok();
                    write!(
                    graph,
                    "[{current}][{faded}]overlay=x='{:.2}-overlay_w/2+{dx}':y='{:.2}-overlay_h/2+{dy}':\
                     enable='{enable}':eof_action=pass[{label}];",
                    layer.x * frame_w,
                    layer.y * frame_h,
                )
                .ok();
                }
                LayerType::Light | LayerType::Spark => {
                    let file = format!("{prefix}glow-{index}.png");
                    let (drift, (still_w, still_h)) = if layer.kind == LayerType::Light {
                        let size = (
                            ((layer.width * frame_w).round() as u32).max(8),
                            ((layer.height * frame_h).round() as u32).max(8),
                        );
                        crate::motion_effects::light_png(
                            directory,
                            &file,
                            size,
                            &layer.color,
                            layer.opacity,
                        )?;
                        // Light drifts a little, so a still frame never looks frozen.
                        (f64::from(size.0) * 0.04, size)
                    } else {
                        let size = ((layer.size * frame_h * 2.0).round() as u32).max(16);
                        crate::motion_effects::spark_png(directory, &file, size, &layer.color)?;
                        (0.0, (size, size))
                    };
                    args.extend(["-loop", "1", "-framerate", "30", "-t"].map(String::from));
                    args.push(format!("{duration:.3}"));
                    args.extend(["-i".to_owned(), file]);
                    let span = (layer.end - layer.start).max(0.1);
                    let ease = (span / 3.0).min(0.6);
                    let mut fades = vec!["format=rgba".to_owned()];
                    if layer.kind == LayerType::Spark && layer.opacity < 1.0 {
                        fades.push(format!("colorchannelmixer=aa={:.3}", layer.opacity));
                    }
                    if layer.enter != Motion::None {
                        fades.push(format!(
                            "fade=t=in:st={:.3}:d={ease:.3}:alpha=1",
                            layer.start
                        ));
                    }
                    if layer.exit != Motion::None {
                        fades.push(format!(
                            "fade=t=out:st={:.3}:d={ease:.3}:alpha=1",
                            layer.end - ease
                        ));
                    }
                    write!(
                        graph,
                        "[{next_input}:v]{}[{prefix}f{index}];\
                         [{current}][{prefix}f{index}]overlay=\
                         x='{:.2}+{drift:.2}*sin(2*PI*t/7)+{dx}':y='{:.2}+{:.2}*sin(2*PI*t/9+1)+{dy}':\
                         enable='{enable}':eof_action=pass:format=auto[{label}];",
                        fades.join(","),
                        layer.x * frame_w - f64::from(still_w) / 2.0,
                        layer.y * frame_h - f64::from(still_h) / 2.0,
                        drift * 0.6,
                    )
                    .ok();
                    next_input += 1;
                }
                LayerType::Canvas => {
                    let canvas = layer
                        .canvas
                        .as_ref()
                        .ok_or_else(|| io::Error::other("A canvas layer has no page"))?;
                    let runtime = crate::canvas_render::active().ok_or_else(|| {
                        io::Error::other(
                            "This animation has a canvas layer. Turn on a canvas renderer plugin \
                             and download its browser in Settings › Plugins.",
                        )
                    })?;
                    let even = |value: f64| ((value / 2.0).round() as u32).max(1) * 2;
                    let (box_w, box_h) =
                        (even(layer.width * frame_w), even(layer.height * frame_h));
                    let span = (layer.end - layer.start).max(0.1);
                    let frames = (span * f64::from(FPS)).ceil() as u32;
                    let folder = format!("{prefix}canvas-{index}");
                    let fonts: Vec<(&str, &str, PathBuf)> = [
                        ("brand-heading", FontRole::Heading),
                        ("brand-body", FontRole::Body),
                    ]
                    .into_iter()
                    .flat_map(|(family, role)| {
                        [("400", FontWeight::Regular), ("700", FontWeight::Bold)].map(
                            move |(weight, font)| {
                                (family, weight, directory.join(font_name(role, font)))
                            },
                        )
                    })
                    .collect();
                    let palette = self.fonts.colors();
                    let theme = serde_json::json!({
                        "colors": palette,
                        "background": spec.background,
                        "text": layer.color,
                        "accent": layer.accent.as_deref().or(spec.light_color.as_deref())
                            .or(palette.iter().find(|color| !color.eq_ignore_ascii_case(&spec.background)).map(String::as_str)),
                    });
                    crate::canvas_render::render_frames(
                        &runtime,
                        &crate::canvas_render::CanvasPage {
                            html: &canvas.html,
                            libraries: &canvas.libraries,
                            values: &canvas.values,
                            fonts: &fonts,
                            theme: &theme,
                            components: self.fonts.components(),
                        },
                        (box_w, box_h),
                        FPS,
                        frames,
                        &directory.join(&folder),
                    )?;
                    let ease = (span / 3.0).min(0.6);
                    let mut fades = vec!["null".to_owned()];
                    if layer.enter != Motion::None {
                        fades.push(format!(
                            "fade=t=in:st={:.3}:d={ease:.3}:alpha=1",
                            layer.start
                        ));
                    }
                    if layer.exit != Motion::None {
                        fades.push(format!(
                            "fade=t=out:st={:.3}:d={ease:.3}:alpha=1",
                            layer.end - ease
                        ));
                    }
                    if layer.opacity < 1.0 {
                        fades.push(format!("colorchannelmixer=aa={:.3}", layer.opacity));
                    }
                    // The browser writes opaque frames without alpha; the switch rebuilds the
                    // filter graph, so the start is an input offset rather than a filter.
                    args.extend([
                        "-itsoffset".to_owned(),
                        format!("{:.3}", layer.start),
                        "-framerate".to_owned(),
                        FPS.to_string(),
                        "-i".to_owned(),
                    ]);
                    args.push(format!("{folder}/f%05d.png"));
                    let input = next_input;
                    next_input += 1;
                    write!(
                        graph,
                        "[{input}:v]format=rgba,{}[{prefix}k{index}];\
                         [{current}][{prefix}k{index}]overlay=x='{:.2}-overlay_w/2+{dx}':\
                         y='{:.2}-overlay_h/2+{dy}':enable='{enable}':eof_action=pass:format=auto[{label}];",
                        fades.join(","),
                        layer.x * frame_w,
                        layer.y * frame_h,
                    )
                    .ok();
                }
                LayerType::Video => {
                    let path = layer
                        .asset_id
                        .and_then(images)
                        .ok_or_else(|| io::Error::other("An animation clip is missing"))?;
                    let (clip_w, clip_h) =
                        clip_size(&path).io_step("Measuring an animation clip")?;
                    let fit = (layer.width * frame_w / clip_w).min(layer.height * frame_h / clip_h);
                    let even = |value: f64| ((value / 2.0).round() as u32).max(1) * 2;
                    let (view_w, view_h) = (even(clip_w * fit), even(clip_h * fit));
                    let span = (layer.end - layer.start).max(0.1);
                    let ease = (span / 3.0).min(0.6);
                    let mut fades = Vec::new();
                    if layer.enter != Motion::None {
                        fades.push(format!(
                            "fade=t=in:st={:.3}:d={ease:.3}:alpha=1",
                            layer.start
                        ));
                    }
                    if layer.exit != Motion::None {
                        fades.push(format!(
                            "fade=t=out:st={:.3}:d={ease:.3}:alpha=1",
                            layer.end - ease
                        ));
                    }
                    if layer.opacity < 1.0 {
                        fades.push(format!("colorchannelmixer=aa={:.3}", layer.opacity));
                    }
                    if fades.is_empty() {
                        fades.push("null".into());
                    }
                    let fades = fades.join(",");
                    let (centre_x, centre_y) = if layer.path.is_empty() {
                        (
                            format!("{:.2}", layer.x * frame_w),
                            format!("{:.2}", layer.y * frame_h),
                        )
                    } else {
                        let keys: Vec<PathKey> = layer
                            .path
                            .iter()
                            .map(|key| PathKey {
                                at: key.at + self.shift,
                                ..*key
                            })
                            .collect();
                        (
                            format!(
                                "({})*{frame_w:.2}",
                                eased(&keys, "t", |key| key.at, |key| key.x)
                            ),
                            format!(
                                "({})*{frame_h:.2}",
                                eased(&keys, "t", |key| key.at, |key| key.y)
                            ),
                        )
                    };
                    let (first, frames) = frame_span(layer.start, layer.end);
                    // Half a frame either side keeps the window on the right frames despite rounding.
                    let place = format!(
                        "x='{centre_x}-overlay_w/2+{dx}':y='{centre_y}-overlay_h/2+{dy}':\
                         enable='between(t,{:.4},{:.4})':eof_action=pass",
                        (first as f64 - 0.5) / f64::from(FPS),
                        ((first + frames) as f64 - 0.5) / f64::from(FPS),
                    );
                    let mut still = |file: &str| -> usize {
                        args.extend(["-loop", "1", "-framerate", "30", "-t"].map(String::from));
                        args.push(format!("{duration:.3}"));
                        args.extend(["-i".to_owned(), file.to_owned()]);
                        next_input += 1;
                        next_input - 1
                    };
                    // A card in the background colour casts the shadow; the clip covers it.
                    if layer.shadow {
                        let file = format!("{prefix}card-{index}.png");
                        let shape = Shape {
                            width: view_w,
                            height: view_h,
                            radius: layer.radius,
                            opacity: 1.0,
                            shadow: Some(frame_h.min(frame_w)),
                            glow: None,
                            tilt: Tilt::None,
                        };
                        let fill = Fill::Color {
                            from: &layer.color,
                            to: None,
                        };
                        shape_png(directory, &file, &fill, &shape)?;
                        let input = still(&file);
                        write!(
                            graph,
                            "[{input}:v]format=rgba,{fades}[{prefix}c{index}];\
                             [{current}][{prefix}c{index}]overlay={place}[{label}c];"
                        )
                        .ok();
                        current = format!("{label}c");
                    }
                    let mask = if layer.radius > 0.0 {
                        let file = format!("{prefix}mask-{index}.png");
                        let shape = Shape {
                            width: view_w,
                            height: view_h,
                            radius: layer.radius,
                            opacity: 1.0,
                            shadow: None,
                            glow: None,
                            tilt: Tilt::None,
                        };
                        let fill = Fill::Color {
                            from: "#FFFFFF",
                            to: None,
                        };
                        shape_png(directory, &file, &fill, &shape)?;
                        Some(still(&file))
                    } else {
                        None
                    };
                    let lights: Vec<(usize, Spotlight)> = layer
                        .spotlight
                        .iter()
                        .enumerate()
                        .map(|(number, light)| {
                            let file = format!("{prefix}light-{index}-{number}.png");
                            spotlight_png(directory, &file, (clip_w, clip_h), light)?;
                            let shifted = Spotlight {
                                from: light.from + self.shift,
                                to: light.to + self.shift,
                                ..*light
                            };
                            Ok((still(&file), shifted))
                        })
                        .collect::<io::Result<_>>()?;
                    // Seeking past the end yields no frames to hold, so the layer would be blank;
                    // start on the clip's last frame instead.
                    let seek = match crate::source_transcripts::media_duration(&path) {
                        Ok(length) => layer.clip_start.min((length - 2.0 / FPS as f64).max(0.0)),
                        Err(_) => layer.clip_start,
                    };
                    // Few decoding threads keep many clip layers within memory.
                    args.extend([
                        "-threads".to_owned(),
                        crate::render_memory::budget().decode_threads.to_string(),
                        "-ss".to_owned(),
                        format!("{seek:.3}"),
                        "-t".to_owned(),
                        format!("{:.3}", span + 1.0),
                        "-i".to_owned(),
                        path.to_string_lossy().into_owned(),
                    ]);
                    let clip = next_input;
                    next_input += 1;
                    let keys: Vec<ZoomKey> = layer
                        .zoom
                        .iter()
                        .map(|key| ZoomKey {
                            at: key.at + self.shift,
                            ..*key
                        })
                        .collect();
                    let camera = if keys.is_empty() {
                        format!("scale={view_w}:{view_h}")
                    } else {
                        // Zooming from twice the size keeps the camera's pixel steps at half a pixel.
                        let scale = keyed(&keys, |key| key.scale);
                        let x = keyed(&keys, |key| key.x);
                        let y = keyed(&keys, |key| key.y);
                        format!(
                            "scale={}:{},zoompan=z='{scale}':\
                             x='max(0,min(iw-iw/zoom,({x})*iw-iw/zoom/2))':\
                             y='max(0,min(ih-ih/zoom,({y})*ih-ih/zoom/2))':\
                             d=1:s={view_w}x{view_h}:fps={FPS}",
                            view_w * 2,
                            view_h * 2,
                        )
                    };
                    write!(
                        graph,
                        "[{clip}:v]fps={FPS},setpts=PTS-STARTPTS,\
                         tpad=stop_mode=clone:stop_duration={seconds:.4},trim=end_frame={frames},\
                         setpts=PTS+{first}/({FPS}*TB),format=rgba[{prefix}lit{index}x];",
                        seconds = frames as f64 / f64::from(FPS),
                    )
                    .ok();
                    // Spotlights go on the clip before the camera, so they follow any zoom.
                    let mut lit = format!("{prefix}lit{index}x");
                    for (number, (input, light)) in lights.iter().enumerate() {
                        write!(
                            graph,
                            "[{input}:v]format=rgba,\
                             fade=t=in:st={from:.3}:d={SPOTLIGHT_EASE}:alpha=1,\
                             fade=t=out:st={out:.3}:d={SPOTLIGHT_EASE}:alpha=1[{prefix}dim{index}x{number}];\
                             [{lit}][{prefix}dim{index}x{number}]overlay=0:0:\
                             enable='between(t,{from:.3},{to:.3})':eof_action=pass[{prefix}lit{index}x{number}];",
                            from = light.from,
                            to = light.to,
                            out = light.to - SPOTLIGHT_EASE,
                        )
                        .ok();
                        lit = format!("{prefix}lit{index}x{number}");
                    }
                    write!(
                        graph,
                        "[{lit}]{camera},setsar=1,format=rgba[{prefix}p{index}];"
                    )
                    .ok();
                    let mut picture = format!("{prefix}p{index}");
                    if let Some(mask) = mask {
                        write!(
                            graph,
                            "[{mask}:v]format=rgba,alphaextract[{prefix}m{index}];\
                             [{picture}][{prefix}m{index}]alphamerge[{prefix}r{index}];"
                        )
                        .ok();
                        picture = format!("{prefix}r{index}");
                    }
                    write!(
                        graph,
                        "[{picture}]{fades}[{prefix}f{index}];\
                         [{current}][{prefix}f{index}]overlay={place}[{label}];"
                    )
                    .ok();
                }
            }
            current = label;
        }
        Ok(current)
    }
}

/// Seconds between the entrances of words in a word-by-word entrance, and how long each takes.
const WORD_STAGGER: f64 = 0.06;
const WORD_EASE: f64 = 0.6;
/// How many characters a second typed text shows.
const TYPE_PER_SECOND: f64 = 32.0;
/// How many times a second a counting number changes, and the longest it counts for.
const COUNT_STEPS_PER_SECOND: f64 = 15.0;
const COUNT_SECONDS: f64 = 1.4;

/// A text layer laid out by its measured font, for drawing word by word or in several colours.
struct RichText<'a> {
    index: usize,
    font: &'a str,
    face: &'a TextFont,
    font_px: f64,
    line_height: f64,
    inset: f64,
    top: f64,
    lines: &'a [&'a str],
    /// Whether each word of the text, in order, is marked for emphasis.
    marked: &'a [bool],
    /// The layer's colour as an FFmpeg colour.
    color: &'a str,
    enable: &'a str,
}

/// Words of one line drawn together: their text, left edge in pixels, line and emphasis, and
/// when they start to arrive.
struct Piece {
    text: String,
    x: f64,
    line: usize,
    marked: bool,
    start: f64,
}

impl LayerTarget<'_> {
    /// Where a line of `width` pixels starts in `layer`.
    fn line_left(&self, layer: &Layer, width: f64) -> f64 {
        let frame_w = f64::from(self.width);
        match layer.align {
            Align::Left => (layer.x - layer.width / 2.0) * frame_w,
            Align::Center => layer.x * frame_w - width / 2.0,
            Align::Right => (layer.x + layer.width / 2.0) * frame_w - width,
        }
    }

    /// Draws a text layer piece by piece: marked words in the accent colour, word-by-word
    /// entrances, a glow and a counting number. Returns the drawn stream's label.
    fn draw_rich_text(
        &self,
        layer: &Layer,
        text: &RichText<'_>,
        input: &str,
        label: &str,
        graph: &mut String,
    ) -> io::Result<String> {
        let (prefix, index, font_px) = (self.prefix, text.index, text.font_px);
        let accent = match &layer.accent {
            Some(accent) => hex_color(accent).ok_or_else(|| io::Error::other("Bad colour"))?,
            None => text.color.to_owned(),
        };
        let counted = if layer.count {
            text.lines
                .iter()
                .position(|line| CountUp::parse(line).is_some())
        } else {
            None
        };
        let masked = matches!(layer.enter, Motion::Reveal | Motion::Wipe);
        let words = layer.enter == Motion::Words;
        let mut pieces = Vec::new();
        let mut word = 0;
        for (number, line) in text.lines.iter().enumerate() {
            let parts: Vec<&str> = line.split_whitespace().collect();
            let first_word = word;
            word += parts.len();
            if Some(number) == counted {
                continue;
            }
            let left = self.line_left(layer, text.face.width(line, font_px));
            let offset = |count: usize| {
                if count == 0 {
                    0.0
                } else {
                    text.face
                        .width(&format!("{} ", parts[..count].join(" ")), font_px)
                }
            };
            let flag = |at: usize| text.marked.get(first_word + at).copied().unwrap_or(false);
            let line_start = if masked {
                layer.start + LINE_STAGGER * number as f64
            } else {
                layer.start
            };
            let mut at = 0;
            while at < parts.len() {
                let mut end = at + 1;
                if !words {
                    while end < parts.len() && flag(end) == flag(at) {
                        end += 1;
                    }
                }
                pieces.push(Piece {
                    text: parts[at..end].join(" "),
                    x: left + offset(at),
                    line: number,
                    marked: flag(at),
                    start: if words {
                        layer.start + WORD_STAGGER * (first_word + at) as f64
                    } else {
                        line_start
                    },
                });
                at = end;
            }
        }
        let typed = layer.enter == Motion::Type;
        if typed {
            // One piece per character, each placed after the measured width of the text before
            // it, so kerning and spacing match the whole line.
            pieces.clear();
            let mut typed_so_far = 0usize;
            let mut word = 0usize;
            for (number, line) in text.lines.iter().enumerate() {
                if Some(number) == counted {
                    word += line.split_whitespace().count();
                    continue;
                }
                let left = self.line_left(layer, text.face.width(line, font_px));
                let mut in_word = false;
                for (byte, character) in line.char_indices() {
                    if character.is_whitespace() {
                        if in_word {
                            word += 1;
                        }
                        in_word = false;
                    } else {
                        in_word = true;
                        let before = &line[..byte];
                        pieces.push(Piece {
                            text: character.to_string(),
                            x: left
                                + if before.is_empty() {
                                    0.0
                                } else {
                                    text.face.width(before, font_px)
                                },
                            line: number,
                            marked: text.marked.get(word).copied().unwrap_or(false),
                            start: layer.start + typed_so_far as f64 / TYPE_PER_SECOND,
                        });
                    }
                    typed_so_far += 1;
                }
                if in_word {
                    word += 1;
                }
                // A line break reads as a short pause before the next line.
                typed_so_far += 3;
            }
        }
        let line_y = |line: usize| text.top + text.line_height * line as f64 + text.inset;
        let (alpha, dx, dy) = motion_expressions(layer, self.width, self.height);
        // Exits apply to word-by-word text too; entrances are each word's own.
        let (exit_alpha, exit_dx, exit_dy) = motion_expressions(
            &Layer {
                enter: Motion::None,
                ..layer.clone()
            },
            self.width,
            self.height,
        );
        let word_expressions = |piece: &Piece, scale: f64| {
            let progress = format!(
                "(1-pow(2,-10*clip((t-{:.3})/{WORD_EASE},0,1)))",
                piece.start
            );
            (
                format!("clip({progress}*1.4,0,1)*{exit_alpha}"),
                format!("({:.2}+({exit_dx}))*{scale}", piece.x),
                format!(
                    "({:.2}+{:.2}*(1-{progress})+({exit_dy}))*{scale}",
                    line_y(piece.line),
                    font_px * 0.3
                ),
            )
        };
        let typed_expressions = |piece: &Piece, scale: f64| {
            (
                format!("gte(t,{:.3})*{exit_alpha}", piece.start),
                format!("({:.2}+({exit_dx}))*{scale}", piece.x),
                format!("({:.2}+({exit_dy}))*{scale}", line_y(piece.line)),
            )
        };
        let plain_expressions = |piece: &Piece, scale: f64| {
            (
                alpha.clone(),
                format!("({:.2}+({dx}))*{scale}", piece.x),
                format!("({:.2}+({dy}))*{scale}", line_y(piece.line)),
            )
        };
        let mut steps = Vec::new();
        if let Some(line) = counted {
            let number = CountUp::parse(text.lines[line]).expect("found above");
            let span = (layer.end - layer.start).max(0.1);
            let seconds = (span * 0.5).clamp(0.5, COUNT_SECONDS);
            let count = (seconds * COUNT_STEPS_PER_SECOND).ceil() as usize;
            for step in 0..=count {
                let share = step as f64 / count as f64;
                let from = layer.start + seconds * share;
                let to = if step == count {
                    layer.end
                } else {
                    layer.start + seconds * (step + 1) as f64 / count as f64
                };
                let shown = number.at(1.0 - (1.0 - share).powi(3));
                let x = self.line_left(layer, text.face.width(&shown, font_px));
                steps.push((shown, x, from, to));
            }
        }
        let mut current = input.to_owned();
        let write_text = |name: &str, content: &str| -> io::Result<()> {
            fs::write(self.directory.join(name), content).io_step("Writing animation text")
        };
        if layer.glow {
            let any_marked = pieces.iter().any(|piece| piece.marked);
            let (half_w, half_h) = (self.width / 2, self.height / 2);
            let mut canvas = format!(
                "color=c=black@0:s={half_w}x{half_h}:r={FPS}:d={:.3},format=rgba",
                self.length
            );
            for (number, piece) in pieces.iter().enumerate() {
                if any_marked && !piece.marked {
                    continue;
                }
                let file = format!("{prefix}glow-{index}-{number}.txt");
                write_text(&file, &piece.text)?;
                let (mut a, x, y) = if words {
                    word_expressions(piece, 0.5)
                } else if typed {
                    typed_expressions(piece, 0.5)
                } else {
                    plain_expressions(piece, 0.5)
                };
                if masked {
                    // A revealed line glows once its letters are uncovered, never before.
                    a = format!("clip((t-{:.3})/0.5,0,1)*{exit_alpha}", piece.start + 0.3);
                }
                let tint = if piece.marked { &accent } else { text.color };
                write!(
                    canvas,
                    ",drawtext=fontfile={}:textfile={file}:expansion=none:y_align=font:fontsize={:.0}:\
                     fontcolor={tint}:borderw={:.0}:bordercolor={tint}:alpha='{a}':x='{x}':y='{y}':enable='{}'",
                    text.font,
                    font_px / 2.0,
                    (font_px * 0.025).max(1.0),
                    text.enable,
                )
                .ok();
            }
            write!(
                graph,
                "{canvas},gblur=sigma={:.2},colorchannelmixer=aa=2,colorchannelmixer=aa=1.3,scale={}:{}[{prefix}glow{index}];\
                 [{current}][{prefix}glow{index}]overlay=0:0:enable='{}':format=auto[{label}g];",
                font_px * 0.12,
                self.width,
                self.height,
                text.enable,
            )
            .ok();
            current = format!("{label}g");
        }
        if masked {
            let mut by_line: Vec<Vec<(String, &str, f64)>> = vec![Vec::new(); text.lines.len()];
            for (number, piece) in pieces.iter().enumerate() {
                let file = format!("{prefix}text-{index}-{number}.txt");
                write_text(&file, &piece.text)?;
                let tint: &str = if piece.marked { &accent } else { text.color };
                by_line[piece.line].push((file, tint, piece.x));
            }
            for (number, parts) in by_line.iter().enumerate() {
                if parts.is_empty() {
                    continue;
                }
                let output = format!("{label}m{number}");
                MaskedLine {
                    font: text.font,
                    pieces: parts
                        .iter()
                        .map(|(file, tint, x)| LinePiece {
                            file,
                            color: tint,
                            anchor: format!("{x:.2}"),
                        })
                        .collect(),
                    font_px,
                    line_height: text.line_height,
                    inset: text.inset,
                    width: f64::from(self.width),
                    left: (layer.x - layer.width / 2.0) * f64::from(self.width),
                    span: layer.width * f64::from(self.width),
                    start: layer.start + LINE_STAGGER * number as f64,
                    length: self.length,
                }
                .draw(
                    layer,
                    &format!("{label}c{number}"),
                    &current,
                    &output,
                    text.top + text.line_height * number as f64,
                    text.enable,
                    graph,
                );
                current = output;
            }
        } else {
            for (number, piece) in pieces.iter().enumerate() {
                let file = format!("{prefix}text-{index}-{number}.txt");
                write_text(&file, &piece.text)?;
                let (a, x, y) = if words {
                    word_expressions(piece, 1.0)
                } else if typed {
                    typed_expressions(piece, 1.0)
                } else {
                    plain_expressions(piece, 1.0)
                };
                let tint = if piece.marked { &accent } else { text.color };
                let output = format!("{label}p{number}");
                write!(
                    graph,
                    "[{current}]drawtext=fontfile={}:textfile={file}:expansion=none:y_align=font:\
                     fontsize={font_px:.0}:fontcolor={tint}:alpha='{a}':x='{x}':y='{y}':\
                     enable='{}'[{output}];",
                    text.font, text.enable,
                )
                .ok();
                current = output;
            }
        }
        if let Some(line) = counted {
            let tint = if text.marked.iter().any(|marked| *marked) {
                &accent
            } else {
                text.color
            };
            for (step, (shown, x, from, to)) in steps.iter().enumerate() {
                let file = format!("{prefix}count-{index}-{step}.txt");
                write_text(&file, shown)?;
                let output = format!("{label}n{step}");
                write!(
                    graph,
                    "[{current}]drawtext=fontfile={}:textfile={file}:expansion=none:y_align=font:\
                     fontsize={font_px:.0}:fontcolor={tint}:alpha='{alpha}':x='{x:.2}+{dx}':\
                     y='{:.2}+{dy}':enable='({})*gte(t,{from:.3})*lt(t,{to:.3})'[{output}];",
                    text.font,
                    line_y(line),
                    text.enable,
                )
                .ok();
                current = output;
            }
        }
        write!(graph, "[{current}]null[{label}];").ok();
        Ok(label.to_owned())
    }
}

/// Keeps a clip moving forward when consecutive scenes play it: a scene that would start the clip
/// before the previous scene stopped it starts where the previous one stopped, so no moment repeats.
pub(crate) fn continue_clips(scenes: &mut [MotionSpec]) {
    let mut reached: Vec<(i64, f64)> = Vec::new();
    for scene in scenes {
        let mut next = Vec::new();
        for layer in &mut scene.layers {
            let (LayerType::Video, Some(id)) = (layer.kind, layer.asset_id) else {
                continue;
            };
            if let Some(&(_, end)) = reached.iter().find(|(clip, _)| *clip == id) {
                let shift = end - layer.clip_start;
                if shift > 0.0 {
                    layer.clip_start = end;
                    follow_clip(layer, shift);
                }
            }
            next.push((id, layer.clip_start + (layer.end - layer.start)));
        }
        reached = next;
    }
}

/// Keeps a layer's spotlights and zoom keys on the clip moments they were placed for after its
/// clip starts `shift` seconds later: they move earlier, and those left too short are dropped.
fn follow_clip(layer: &mut Layer, shift: f64) {
    for light in &mut layer.spotlight {
        light.from = (light.from - shift).max(layer.start);
        light.to -= shift;
    }
    layer
        .spotlight
        .retain(|light| light.to - light.from >= 2.0 * SPOTLIGHT_EASE);
    if !layer.zoom.is_empty() {
        for key in &mut layer.zoom {
            key.at -= shift;
        }
        let before = layer.zoom.iter().rposition(|key| key.at <= layer.start);
        if let Some(first) = before {
            layer.zoom.drain(..first);
        }
    }
}

/// An FFmpeg expression of the stream time `it` that eases a value through `keys`: it holds the
/// first key's value before it, eases between neighbouring keys and holds the last value after.
fn keyed(keys: &[ZoomKey], value: impl Fn(&ZoomKey) -> f64) -> String {
    eased(keys, "it", |key| key.at, value)
}

/// An FFmpeg expression of the time variable `time` that eases a value through `keys`, each at
/// `at(key)` seconds: it holds the first key's value before it, eases between neighbouring keys and
/// holds the last value after.
fn eased<K>(keys: &[K], time: &str, at: impl Fn(&K) -> f64, value: impl Fn(&K) -> f64) -> String {
    let Some(last) = keys.last() else {
        return "1".into();
    };
    let mut expression = format!("{:.4}", value(last));
    for pair in keys.windows(2).rev() {
        let (from, to) = (&pair[0], &pair[1]);
        let (a, b) = (value(from), value(to));
        let gap = at(to) - at(from);
        let between = if gap < 0.01 {
            format!("{b:.4}")
        } else {
            format!(
                "{a:.4}+({:.4})*(1-cos(PI*({time}-{:.3})/{gap:.3}))/2",
                b - a,
                at(from)
            )
        };
        expression = format!("if(lt({time},{:.3}),{between},{expression})", at(to));
    }
    format!(
        "if(lt({time},{:.3}),{:.4},{expression})",
        at(&keys[0]),
        value(&keys[0])
    )
}

/// The width and height of a clip's first video stream.
fn clip_size(path: &Path) -> io::Result<(f64, f64)> {
    let output = crate::quiet_command(crate::media_tools::ffprobe())
        .args(["-v", "error", "-select_streams", "v:0", "-show_entries"])
        .args(["stream=width,height", "-of", "csv=p=0:s=x"])
        .arg(path)
        .stdin(Stdio::null())
        .launch_output()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let (width, height) = text
        .trim()
        .split_once('x')
        .and_then(|(w, h)| Some((w.parse::<f64>().ok()?, h.parse::<f64>().ok()?)))
        .filter(|(w, h)| *w >= 2.0 && *h >= 2.0)
        .ok_or_else(|| io::Error::other("An animation clip has no picture"))?;
    Ok((width, height))
}

/// What fills a pre-rendered shape: a colour, optionally fading diagonally into another, or an
/// image fitted inside the shape.
enum Fill<'a> {
    Color { from: &'a str, to: Option<&'a str> },
    Image(&'a Path),
}

struct Shape {
    width: u32,
    height: u32,
    radius: f64,
    opacity: f64,
    /// The frame's shorter side when the shape casts a shadow, which sets the shadow's size.
    shadow: Option<f64>,
    /// The frame's shorter side when the shape glows in its colour, which sets the glow's size.
    glow: Option<f64>,
    tilt: Tilt,
}

fn channels(color: &str) -> io::Result<[u8; 3]> {
    let digits = hex_color(color).ok_or_else(|| io::Error::other("Bad colour"))?;
    let value = u32::from_str_radix(&digits[2..], 16).map_err(io::Error::other)?;
    Ok([(value >> 16) as u8, (value >> 8) as u8, value as u8])
}

/// Renders one still of a box or image with rounded corners, a gradient and a soft shadow into
/// `file` inside `directory`. The shadow pads the still evenly, so its centre stays the shape's.
/// A clip-sized dark veil with a clear, rounded, softly edged window where the spotlight falls.
fn spotlight_png(
    directory: &Path,
    file: &str,
    (clip_w, clip_h): (f64, f64),
    light: &Spotlight,
) -> io::Result<()> {
    let (width, height) = (
        clip_w.round().max(2.0) as u32,
        clip_h.round().max(2.0) as u32,
    );
    let (half_w, half_h) = (light.width * clip_w / 2.0, light.height * clip_h / 2.0);
    let radius = (half_w.min(half_h) * 0.5).min(clip_w.min(clip_h) * 0.02);
    let feather = (clip_w.min(clip_h) * 0.008).max(2.0);
    let outside = format!(
        "(hypot(max(abs(X-{cx:.1})-{inner_w:.1},0),max(abs(Y-{cy:.1})-{inner_h:.1},0))-{radius:.1})",
        cx = light.x * clip_w,
        cy = light.y * clip_h,
        inner_w = half_w - radius,
        inner_h = half_h - radius,
    );
    let status = crate::quiet_command(crate::media_tools::ffmpeg())
        .args(["-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i"])
        .arg(format!("color=c=black:s={width}x{height}:d=0.1"))
        .arg("-vf")
        .arg(format!(
            "format=rgba,geq=r=0:g=0:b=0:a='{:.1}*clip({outside}/{feather:.1}+0.5,0,1)'",
            255.0 * SPOTLIGHT_DIM
        ))
        .args(["-frames:v", "1"])
        .arg(directory.join(file))
        .stdin(Stdio::null())
        .launch_status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other("Could not draw a spotlight"))
    }
}

fn shape_png(directory: &Path, file: &str, fill: &Fill, shape: &Shape) -> io::Result<()> {
    let (width, height) = (shape.width.max(2), shape.height.max(2));
    let radius = format!("({:.4}*min(W,H))", shape.radius);
    let mask = if shape.radius > 0.0 {
        format!(
            "*clip({radius}+0.5-hypot(max(max({radius}-X,X-(W-1-{radius})),0),\
             max(max({radius}-Y,Y-(H-1-{radius})),0)),0,1)"
        )
    } else {
        String::new()
    };
    let opacity = shape.opacity.clamp(0.0, 1.0);
    let mut args: Vec<String> = ["-nostdin", "-v", "error"].map(String::from).to_vec();
    let mut graph = match fill {
        Fill::Color { from, to } => {
            let start = channels(from)?;
            let end = to.map(channels).transpose()?.unwrap_or(start);
            let channel = |index: usize| {
                let (a, b) = (f64::from(start[index]), f64::from(end[index]));
                format!("{a:.1}+({:.1})*(X/W+Y/H)/2", b - a)
            };
            args.extend(["-f", "lavfi", "-i"].map(String::from));
            args.push(format!("color=c=black:s={width}x{height}:d=0.1"));
            format!(
                "[0:v]format=rgba,geq=r='{}':g='{}':b='{}':a='{:.1}{mask}'[shape]",
                channel(0),
                channel(1),
                channel(2),
                255.0 * opacity,
            )
        }
        Fill::Image(path) => {
            args.push("-i".into());
            args.push(path.to_string_lossy().into_owned());
            format!(
                "[0:v]scale={width}:{height}:force_original_aspect_ratio=decrease,format=rgba,\
                 geq=r='r(X,Y)':g='g(X,Y)':b='b(X,Y)':a='alpha(X,Y)*{opacity:.3}{mask}'[shape]"
            )
        }
    };
    let mut shaped = "[shape]";
    if let (Some(frame), Fill::Color { from, .. }) = (shape.glow, fill) {
        let [r, g, b] = channels(from)?;
        let pad = (frame * 0.035).round().max(6.0) as u32;
        write!(
            graph,
            ";[shape]split[core][halo];\
             [halo]geq=r={r}:g={g}:b={b}:a='alpha(X,Y)*0.9',pad=iw+{double}:ih+{double}:{pad}:{pad}:color=black@0,\
             gblur=sigma={sigma:.1}[haze];[haze][core]overlay={pad}:{pad}:format=auto[glowing]",
            double = pad * 2,
            sigma = f64::from(pad) / 2.2,
        )
        .ok();
        shaped = "[glowing]";
    }
    let output = match shape.shadow {
        Some(frame) => {
            let pad = (frame * 0.04).round().max(4.0) as u32;
            let drop = pad / 3;
            write!(
                graph,
                ";{shaped}split[top][under];\
                 [under]geq=r=0:g=0:b=0:a='alpha(X,Y)*0.4',pad=iw+{double}:ih+{double}:{pad}:{low}:color=black@0,\
                 gblur=sigma={sigma:.1}[soft];\
                 [soft][top]overlay={pad}:{pad}:format=auto[out]",
                double = pad * 2,
                low = pad + drop,
                sigma = f64::from(pad) / 2.5,
            )
            .ok();
            "[out]"
        }
        None => shaped,
    };
    let output = match shape.tilt.filter() {
        Some(perspective) => {
            // A clear margin keeps the warp from smearing the shape's edges outwards.
            let margin = (f64::from(width.max(height)) * 0.03).round().max(4.0) as u32;
            write!(
                graph,
                ";{output}pad=iw+{double}:ih+{double}:{margin}:{margin}:color=black@0,{perspective}[tilted]",
                double = margin * 2,
            )
            .ok();
            "[tilted]"
        }
        None => output,
    };
    args.extend([
        "-filter_complex".into(),
        graph,
        "-map".into(),
        output.into(),
    ]);
    args.extend(["-frames:v", "1", "-update", "1", "-y"].map(String::from));
    args.push(file.to_owned());
    let status = crate::quiet_command(crate::media_tools::ffmpeg())
        .args(&args)
        .current_dir(directory)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .launch_status()?;
    if status.success() && directory.join(file).is_file() {
        Ok(())
    } else {
        Err(io::Error::other("Could not draw an animation shape"))
    }
}

/// Draws `spec` over a video stream in a larger filter graph, starting `at` seconds into it.
/// Returns the label of the drawn stream.
#[allow(clippy::too_many_arguments)]
pub(crate) fn overlay_graph(
    spec: &MotionSpec,
    (width, height): (u32, u32),
    directory: &Path,
    prefix: &str,
    at: f64,
    base: &str,
    (first_input, layers): (usize, std::ops::Range<usize>),
    graph: &mut String,
    args: &mut Vec<String>,
    images: &dyn Fn(i64) -> Option<PathBuf>,
    fonts: &BrandKit,
) -> io::Result<String> {
    ensure_fonts(directory, fonts)?;
    LayerTarget {
        width,
        height,
        directory,
        prefix,
        shift: at,
        length: at + spec.duration_seconds,
        fonts,
        layers,
    }
    .draw(spec, base, first_input, graph, args, images)
}

/// Builds the FFmpeg arguments that render `spec` at `width`×`height` into `output` (a name inside
/// `directory`) in one run. Text files are written next to it. `images` resolves asset IDs to files.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn render_arguments(
    spec: &MotionSpec,
    width: u32,
    height: u32,
    directory: &Path,
    output: &str,
    images: &dyn Fn(i64) -> Option<PathBuf>,
    fonts: &BrandKit,
    audio: Option<&Path>,
) -> io::Result<Vec<String>> {
    let pass = Pass {
        layers: 0..spec.layers.len(),
        previous: None,
        last: true,
    };
    pass_arguments(
        spec,
        (width, height),
        directory,
        output,
        images,
        fonts,
        audio,
        &pass,
    )
}

/// One FFmpeg run of an animation drawn in several: the layers it draws, the previous run's video
/// it draws onto (none for the first), and whether it finishes the video.
pub(crate) struct Pass<'a> {
    pub layers: std::ops::Range<usize>,
    pub previous: Option<&'a str>,
    pub last: bool,
}

/// The units a layer's inputs take, each about 18 MB: each input holds decoder and queue
/// buffers, so a run opening every layer of a large animation, or every animation on a long cut,
/// could exhaust memory and the files one process may open. The units a layer's inputs take: a clip's decoder and card about four, any other picture or
/// text one, and its sound effect one more.
pub(crate) fn layer_units(layer: &Layer) -> usize {
    let picture = match layer.kind {
        LayerType::Video => 4 + layer.spotlight.len(),
        _ => 1,
    };
    picture + usize::from(layer.sound_asset_id.is_some())
}

/// Splits drawing the layers of `specs`, in order, into FFmpeg runs of at most `budget` units
/// (see `render_memory`); drawing past it happens in further runs over the previous run's video.
/// The first run has `first` units taken by its own inputs, each later run `later` by the
/// previous video.
/// Each run lists (spec index, layer range); there is always at least one run.
pub(crate) fn plan_runs(
    budget: usize,
    specs: &[&MotionSpec],
    first: usize,
    later: usize,
) -> Vec<Vec<(usize, std::ops::Range<usize>)>> {
    let mut runs: Vec<Vec<(usize, std::ops::Range<usize>)>> = vec![Vec::new()];
    let mut used = first;
    for (number, spec) in specs.iter().enumerate() {
        for (index, layer) in spec.layers.iter().enumerate() {
            let units = layer_units(layer);
            if used + units > budget && runs.last().is_some_and(|run| !run.is_empty()) {
                runs.push(Vec::new());
                used = later;
            }
            used += units;
            let run = runs.last_mut().expect("there is always a run");
            match run.last_mut() {
                Some((spec, range)) if *spec == number && range.end == index => range.end += 1,
                _ => run.push((number, index..index + 1)),
            }
        }
    }
    runs
}

/// The arguments of one run of `spec`: the first draws the background, atmosphere and sound bed;
/// later ones draw onto the previous run's video, whose sound they carry; only the last adds film
/// grain and the final encoding. Earlier runs keep near-lossless picture and uncompressed sound.
#[allow(clippy::too_many_arguments)]
fn pass_arguments(
    spec: &MotionSpec,
    (width, height): (u32, u32),
    directory: &Path,
    output: &str,
    images: &dyn Fn(i64) -> Option<PathBuf>,
    fonts: &BrandKit,
    audio: Option<&Path>,
    pass: &Pass,
) -> io::Result<Vec<String>> {
    let duration = spec.duration_seconds;
    let background = hex_color(&spec.background).ok_or_else(|| io::Error::other("Bad colour"))?;
    let mut args: Vec<String> = ["-nostdin", "-v", "error", "-filter_threads", "1"]
        .map(String::from)
        .to_vec();
    let mut graph = String::new();
    let mut base = "0:v".to_owned();
    let mut first_input = 1;
    let mut bed = "0:a:0";
    if let Some(previous) = pass.previous {
        let threads = crate::render_memory::budget().decode_threads.to_string();
        args.extend(["-threads", &threads, "-i", previous].map(String::from));
    } else {
        first_input = 2;
        bed = "1:a:0";
        args.extend(["-f", "lavfi", "-i"].map(String::from));
        match &spec.background_to {
            Some(to) => {
                let fill = Fill::Color {
                    from: &spec.background,
                    to: Some(to),
                };
                let shape = Shape {
                    width,
                    height,
                    radius: 0.0,
                    opacity: 1.0,
                    shadow: None,
                    glow: None,
                    tilt: Tilt::None,
                };
                shape_png(directory, "background.png", &fill, &shape)?;
                args.truncate(args.len() - 3);
                args.extend(["-loop", "1", "-framerate", "30", "-t"].map(String::from));
                args.push(format!("{duration:.3}"));
                args.extend(["-i".into(), "background.png".into()]);
            }
            None => args.push(format!(
                "color=c={background}:s={width}x{height}:r={FPS}:d={duration:.3}"
            )),
        }
        match audio {
            Some(audio) => args.extend(["-i".to_owned(), audio.to_string_lossy().into_owned()]),
            None => {
                args.extend(["-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo"].map(String::from))
            }
        }
        if !spec.atmosphere.is_none() {
            let color = spec
                .light_color
                .clone()
                .or_else(|| spec.layers.iter().find_map(|layer| layer.accent.clone()))
                .unwrap_or_else(|| "#FFFFFF".to_owned());
            crate::motion_effects::atmosphere_png(
                directory,
                "atmosphere.png",
                spec.atmosphere,
                (width, height),
                &color,
                spec.background_to.as_deref(),
                &spec.background,
            )?;
            args.extend(["-loop", "1", "-framerate", "30", "-t"].map(String::from));
            args.push(format!("{duration:.3}"));
            args.extend(["-i".to_owned(), "atmosphere.png".to_owned()]);
            write!(
                graph,
                "[2:v]format=rgba[air];[0:v][air]overlay={}:format=auto[lit];",
                crate::motion_effects::atmosphere_drift((width, height)),
            )
            .ok();
            base = "lit".into();
            first_input = 3;
        }
    }
    // Files a layer writes are named after the output, so parts rendering side by side in one
    // folder keep their own.
    let prefix: String = output
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .chain(['_'])
        .collect();
    let layers = LayerTarget {
        width,
        height,
        directory,
        prefix: &prefix,
        shift: 0.0,
        length: duration,
        fonts,
        layers: pass.layers.clone(),
    };
    let mut current = layers.draw(spec, &base, first_input, &mut graph, &mut args, images)?;
    if spec.film && pass.last {
        // Grain shows on any background; darkened corners only flatter dark ones.
        let light = crate::motion_effects::lightness(&spec.background) > 0.6;
        let corners = if light { "" } else { "vignette=angle=PI/4.5," };
        let grain = if light { 4 } else { 7 };
        write!(
            graph,
            "[{current}]{corners}noise=alls={grain}:allf=t+u[film];"
        )
        .ok();
        current = "film".into();
    }
    let pixel_format = if width.is_multiple_of(2) && height.is_multiple_of(2) {
        "yuv420p"
    } else {
        "yuv444p"
    };
    write!(graph, "[{current}]format={pixel_format},setsar=1[out]").ok();
    // Sound effects mix over the soundtrack (narration or silence) at each layer's entrance.
    // The soundtrack is padded to exactly the animation's length: an endless pad in the same
    // graph as the picture occasionally deadlocked FFmpeg 8.
    let mut mix = format!(
        ";[{bed}]aformat=sample_rates=48000:channel_layouts=stereo,apad=whole_dur={duration:.3},atrim=end={duration:.3}[bed]"
    );
    let mut inputs = vec!["[bed]".to_owned()];
    for (index, layer) in spec.layers.iter().enumerate() {
        if !pass.layers.contains(&index) {
            continue;
        }
        if let Some(path) = layer.sound_asset_id.and_then(images) {
            let input = args.iter().filter(|arg| *arg == "-i").count();
            args.extend(["-i".to_owned(), path.to_string_lossy().into_owned()]);
            let delay = (layer.start * 1000.0).round() as u64;
            // The sound plays to its end, fading out only if the animation ends first.
            let fade = (duration - layer.start - 0.3).max(0.0);
            write!(
                mix,
                ";[{input}:a:0]aformat=sample_rates=48000:channel_layouts=stereo,\
                 afade=t=out:st={fade:.3}:d=0.3,adelay={delay}:all=1[fx{index}]"
            )
            .ok();
            inputs.push(format!("[fx{index}]"));
        }
    }
    if inputs.len() == 1 {
        mix.push_str(";[bed]anull[audio]");
    } else {
        write!(
            mix,
            ";{}amix=inputs={}:normalize=0:duration=first[audio]",
            inputs.join(""),
            inputs.len()
        )
        .ok();
    }
    graph.push_str(&mix);
    args.extend(["-filter_complex".into(), graph]);
    args.extend(["-map", "[out]", "-map", "[audio]", "-t"].map(String::from));
    args.push(format!("{duration:.3}"));
    args.extend(["-r", "30", "-c:v", "libx264", "-threads"].map(String::from));
    args.push(crate::render_memory::budget().encode_threads.to_string());
    if pass.last && output.ends_with(".mov") {
        // A part of a longer video keeps uncompressed sound: compressed parts each carry encoder
        // padding, which would add up when the parts are joined and pull the sound out of sync.
        args.extend(["-c:a", "pcm_s16le", "-ar", "48000", "-ac", "2"].map(String::from));
    } else if pass.last {
        args.extend(
            [
                "-c:a",
                "aac",
                "-ar",
                "48000",
                "-ac",
                "2",
                "-movflags",
                "+faststart",
            ]
            .map(String::from),
        );
    } else {
        args.extend(
            [
                "-crf",
                "12",
                "-pix_fmt",
                pixel_format,
                "-c:a",
                "pcm_s16le",
                "-ar",
                "48000",
                "-ac",
                "2",
            ]
            .map(String::from),
        );
    }
    args.extend(["-y".to_owned(), output.to_owned()]);
    Ok(args)
}

/// Runs FFmpeg in `directory`, calling `check` while it works so callers can keep a lease or stop.
/// How long FFmpeg may go without its output growing before it is considered stuck.
const STALL: Duration = Duration::from_secs(30);
const ATTEMPTS: usize = 3;

/// Filter graphs longer than this are read from a file: a command line has a length limit (about
/// 32,000 characters on Windows), and a graph grows with every layer, cut and sound.
const INLINE_GRAPH: usize = 8 * 1024;

/// The arguments that give FFmpeg `graph`: inline when short, else written to `<name>.graph` in
/// `directory` and read from there.
pub(crate) fn graph_argument(
    directory: &Path,
    name: &str,
    graph: String,
) -> io::Result<Vec<std::ffi::OsString>> {
    if graph.len() <= INLINE_GRAPH {
        return Ok(vec!["-filter_complex".into(), graph.into()]);
    }
    let path = directory.join(format!("{name}.graph"));
    fs::write(&path, graph)?;
    Ok(vec!["-/filter_complex".into(), path.into_os_string()])
}

pub(crate) fn run_ffmpeg(
    directory: &Path,
    args: &[String],
    check: &mut dyn FnMut() -> Result<(), Box<dyn Error>>,
) -> Result<(), Box<dyn Error>> {
    let mut args = args.to_vec();
    if let Some(at) = args.iter().position(|arg| arg == "-filter_complex")
        && args
            .get(at + 1)
            .is_some_and(|graph| graph.len() > INLINE_GRAPH)
    {
        let name = format!("{}.graph", args.last().map_or("render", String::as_str));
        fs::write(directory.join(&name), &args[at + 1])?;
        args[at] = "-/filter_complex".into();
        args[at + 1] = name;
    }
    let args = &args[..];
    for attempt in 1..=ATTEMPTS {
        match run_ffmpeg_once(directory, args, check)? {
            Some(()) => return Ok(()),
            None if attempt < ATTEMPTS => {
                eprintln!("FFmpeg stalled; retrying ({attempt}/{ATTEMPTS})");
                crate::telemetry::warn(
                    "FFmpeg stalled and was restarted",
                    &[("program", "arrumo-ffmpeg".into())],
                );
            }
            None => {}
        }
    }
    Err(io::Error::other("FFmpeg stopped making progress").into())
}

/// The exit code, or on Unix the signal that ended the process, such as a crash.
fn describe_exit(status: std::process::ExitStatus) -> String {
    #[cfg(unix)]
    if let Some(signal) = std::os::unix::process::ExitStatusExt::signal(&status) {
        return format!("ended by signal {signal}");
    }
    status.code().map_or_else(
        || "no exit code".to_owned(),
        |code| format!("exit code {code}"),
    )
}

/// Runs FFmpeg once. `Ok(None)` means it stalled and was stopped.
fn run_ffmpeg_once(
    directory: &Path,
    args: &[String],
    check: &mut dyn FnMut() -> Result<(), Box<dyn Error>>,
) -> Result<Option<()>, Box<dyn Error>> {
    let output = args.last().map(|name| directory.join(name));
    let size = || {
        output
            .as_ref()
            .and_then(|path| fs::metadata(path).ok())
            .map_or(0, |meta| meta.len())
    };
    let mut grown = (size(), Instant::now());
    let log = directory.join(format!(
        "{}.errors.txt",
        args.last().map_or("ffmpeg", String::as_str)
    ));
    let mut process = crate::quiet_command(crate::media_tools::ffmpeg())
        .args(args)
        .current_dir(directory)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(fs::File::create(&log).io_step("Creating a file")?)
        .launch()
        .map_err(|error| {
            io::Error::new(error.kind(), format!("FFmpeg could not start: {error}"))
        })?;
    let mut last = Instant::now();
    loop {
        if let Some(status) = process.try_wait()? {
            let errors = fs::read_to_string(&log).unwrap_or_default();
            let _ = fs::remove_file(&log);
            if status.success() {
                return Ok(Some(()));
            }
            return Err(crate::render_memory::ffmpeg_error(
                status,
                &format!("FFmpeg could not render ({})", describe_exit(status)),
                &errors,
                args,
            ));
        }
        if last.elapsed() >= Duration::from_secs(2) {
            last = Instant::now();
            if let Err(error) = check() {
                let _ = process.kill();
                let _ = process.wait();
                let _ = fs::remove_file(&log);
                return Err(error);
            }
            let now = size();
            if now != grown.0 {
                grown = (now, Instant::now());
            } else if grown.1.elapsed() >= STALL {
                let _ = process.kill();
                let _ = process.wait();
                let _ = fs::remove_file(&log);
                return Ok(None);
            }
        }
        thread::sleep(Duration::from_millis(100));
    }
}

/// Renders `spec` to `output` (inside `directory`) at the given size.
pub(crate) fn render_spec(
    spec: &MotionSpec,
    size: (u32, u32),
    directory: &Path,
    output: &str,
    images: &dyn Fn(i64) -> Option<PathBuf>,
    fonts: &BrandKit,
    check: &mut dyn FnMut() -> Result<(), Box<dyn Error>>,
) -> Result<(), Box<dyn Error>> {
    render_spec_with_audio(spec, size, directory, output, images, fonts, None, check)
}

/// Renders `spec` with `audio` as its soundtrack, padded with silence to the spec's duration.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_spec_with_audio(
    spec: &MotionSpec,
    (width, height): (u32, u32),
    directory: &Path,
    output: &str,
    images: &dyn Fn(i64) -> Option<PathBuf>,
    fonts: &BrandKit,
    audio: Option<&Path>,
    check: &mut dyn FnMut() -> Result<(), Box<dyn Error>>,
) -> Result<(), Box<dyn Error>> {
    ensure_fonts(directory, fonts)?;
    // The first run also opens the background, the sound bed and the atmosphere.
    let runs = plan_runs(crate::render_memory::budget().run_units, &[spec], 3, 3);
    let count = runs.len();
    let mut previous: Option<String> = None;
    for (number, run) in runs.into_iter().enumerate() {
        let last = number + 1 == count;
        let name = if last {
            output.to_owned()
        } else {
            format!("{output}-run-{number}.mov")
        };
        let pass = Pass {
            layers: run.first().map_or(0..0, |(_, range)| range.clone()),
            previous: previous.as_deref(),
            last,
        };
        let args = pass_arguments(
            spec,
            (width, height),
            directory,
            &name,
            images,
            fonts,
            audio,
            &pass,
        )?;
        let made = run_ffmpeg(directory, &args, check);
        if let Some(previous) = &previous {
            let _ = fs::remove_file(directory.join(previous));
        }
        made?;
        previous = Some(name);
    }
    Ok(())
}

/// Frames in an animation's thumbnail, sampled evenly across it.
const SUMMARY_FRAMES: u32 = 6;

/// Saves a thumbnail that summarises a rendered animation: six moments across its length in a
/// three-by-two grid, so the motion reads at a glance.
pub(crate) fn render_thumbnail(
    directory: &Path,
    video: &str,
    seconds: f64,
    output: &str,
) -> Result<(), Box<dyn Error>> {
    render_summary(directory, video, seconds, output, false)
}

/// The frame guides an agent reviews an animation against: thirds, and the safe margin text
/// must stay inside.
const REVIEW_GUIDES: &str = "drawgrid=w=iw/3:h=ih/3:t=1:c=white@0.35,\
     drawbox=x=iw*0.06:y=ih*0.06:w=iw*0.88:h=ih*0.88:c=yellow@0.8:t=2";

/// Like `render_thumbnail`, with a thirds grid and the safe margin drawn on every frame, for an
/// agent checking layout. Never shown to the creator.
pub(crate) fn render_review_sheet(
    directory: &Path,
    video: &str,
    seconds: f64,
    output: &str,
) -> Result<(), Box<dyn Error>> {
    render_summary(directory, video, seconds, output, true)
}

fn render_summary(
    directory: &Path,
    video: &str,
    seconds: f64,
    output: &str,
    guides: bool,
) -> Result<(), Box<dyn Error>> {
    let frame_filter = if guides {
        format!("scale=480:-2,{REVIEW_GUIDES}")
    } else {
        "scale=480:-2".to_owned()
    };
    // Sample the middle of each sixth so the first and last frames (often empty) are skipped.
    let step = seconds.max(0.1) / f64::from(SUMMARY_FRAMES);
    for frame in 0..SUMMARY_FRAMES {
        let at = (step * (f64::from(frame) + 0.5)).min((seconds - 0.05).max(0.0));
        let name = format!("summary-{frame}.png");
        let args: Vec<String> = [
            "-nostdin",
            "-v",
            "error",
            "-ss",
            &format!("{at:.3}"),
            "-i",
            video,
            "-frames:v",
            "1",
            "-vf",
            &frame_filter,
            "-y",
            &name,
        ]
        .map(String::from)
        .to_vec();
        run_ffmpeg(directory, &args, &mut || Ok(()))?;
    }
    let args: Vec<String> = [
        "-nostdin",
        "-v",
        "error",
        "-framerate",
        "1",
        "-start_number",
        "0",
        "-i",
        "summary-%d.png",
        "-vf",
        "tile=3x2:padding=6:margin=6:color=0x101418",
        "-frames:v",
        "1",
        "-y",
        output,
    ]
    .map(String::from)
    .to_vec();
    let made = run_ffmpeg(directory, &args, &mut || Ok(()));
    for frame in 0..SUMMARY_FRAMES {
        let _ = fs::remove_file(directory.join(format!("summary-{frame}.png")));
    }
    made
}

/// SubRip captions timed to when each scene plays: its spoken words when it is narrated,
/// otherwise its on-screen text.
pub(crate) fn storyboard_subtitles(scenes: &[MotionSpec], spoken: &[Option<&str>]) -> String {
    let stamp = |seconds: f64| {
        let total = (seconds * 1000.0).round() as u64;
        format!(
            "{:02}:{:02}:{:02},{:03}",
            total / 3_600_000,
            total / 60_000 % 60,
            total / 1000 % 60,
            total % 1000
        )
    };
    let mut srt = String::new();
    let mut offset = 0.0;
    let mut cue = 1;
    for (index, scene) in scenes.iter().enumerate() {
        let mut lines: Vec<&str> = Vec::new();
        if let Some(words) = spoken
            .get(index)
            .copied()
            .flatten()
            .filter(|words| !words.trim().is_empty())
        {
            lines.push(words);
        }
        let narrated = !lines.is_empty();
        for layer in scene.layers.iter().filter(|_| !narrated) {
            if let Some(text) = layer.text.as_deref()
                && !lines.contains(&text)
            {
                lines.push(text);
            }
        }
        if !lines.is_empty() {
            let end = offset + scene.duration_seconds - 0.05;
            let _ = write!(
                srt,
                "{cue}\n{} --> {}\n{}\n\n",
                stamp(offset),
                stamp(end),
                lines.join("\n")
            );
            cue += 1;
        }
        offset += scene.duration_seconds;
    }
    srt
}

/// A clip layer's first frame and frame count on the output's frame grid. A clip whose frames
/// fell between the grid's would leave a frame where neither it nor the clip before it is drawn,
/// flashing the background at a cut.
fn frame_span(start: f64, end: f64) -> (i64, i64) {
    let fps = f64::from(FPS);
    let first = (start * fps).round() as i64;
    let last = ((end * fps).round() as i64).max(first + 1);
    (first, last - first)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_layers_meet_on_the_frame_grid() {
        let (first, frames) = frame_span(14.75, 16.625);
        assert_eq!(frame_span(16.625, 19.625).0, first + frames);
        assert_eq!(frame_span(1.25, 4.25), (38, 90));
        assert_eq!(frame_span(2.0, 2.0), (60, 1));
    }

    fn answer() -> Value {
        json!({
            "title": "Subscribe",
            "kind": "animation",
            "usage": "End card",
            "durationSeconds": 3,
            "background": "#102030",
            "layers": [
                {"type": "box", "text": null, "assetId": null, "x": 0.5, "y": 0.8, "width": 0.6,
                 "height": 0.12, "size": 0.05, "color": "#E03030", "bold": false, "opacity": 1,
                 "start": 0, "end": 3, "enter": "rise", "exit": "fade", "sound": "whoosh"},
                {"type": "text", "text": "Subscribe for more", "assetId": null, "x": 0.5, "y": 0.8,
                 "width": 0.6, "height": 0.1, "size": 0.06, "color": "#FFFFFF", "bold": true,
                 "opacity": 1, "start": 0.3, "end": 3, "enter": "slide-left", "exit": "none"},
                {"type": "image", "text": null, "assetId": 99, "x": 0.5, "y": 0.3, "width": 0.3,
                 "height": 0.3, "size": 0.05, "color": "#FFFFFF", "bold": false, "opacity": 1,
                 "start": 0, "end": 3, "enter": "fade", "exit": "fade"}
            ]
        })
    }

    #[test]
    // The Windows runner's FFmpeg 9.1 from Chocolatey returns no frame here; the app ships its
    // own FFmpeg build.
    #[cfg_attr(windows, ignore = "FFmpeg 9.1 on the Windows runner; see TODO")]
    fn canvas_layers_draw_their_page_with_template_values() {
        let canvas_layer = json!({"type": "canvas", "text": "ignored", "assetId": null, "x": 0.25, "y": 0.5,
            "width": 0.5, "height": 1.0, "size": 0.05, "color": "#00FF00", "bold": false, "opacity": 1,
            "start": 0.5, "end": 2, "enter": "none", "exit": "none",
            "canvas": {"html": "<canvas id=c></canvas><script type=module>import { ease } from 'tween';\
const c = document.getElementById('c'); c.width = arrumo.width; c.height = arrumo.height;\
const g = c.getContext('2d'); window.render = (t) => { g.clearRect(0, 0, c.width, c.height);\
g.fillStyle = arrumo.values.tint; g.fillRect(0, 0, c.width, c.height * ease(Math.min(t, 1))); };</script>",
                "libraries": ["tween", "missing"]}});
        let mut answer = answer();
        answer["layers"] = json!([canvas_layer]);
        answer["inputs"] = json!([{"key": "tint", "label": "Tint", "kind": "text", "default": "#00ff00",
            "maxLength": 20, "tips": "", "dos": [], "donts": []}]);
        assert!(
            MotionSpec::from_answer(&answer, |_| true).is_err(),
            "without a renderer a canvas layer is dropped"
        );
        if !crate::canvas_render::use_test_runtime() {
            eprintln!(
                "skipped: set ARRUMO_TEST_CANVAS_BROWSER to a headless browser and install FFmpeg"
            );
            return;
        }
        assert!(spec_schema(&[]).to_string().contains("\"canvas\""));
        assert!(spec_guide().contains("window.render"));
        let spec = MotionSpec::from_answer(&answer, |_| true).unwrap();
        let layer = &spec.layers[0];
        assert_eq!(layer.text, None);
        assert_eq!(layer.canvas.as_ref().unwrap().libraries, ["tween"]);
        assert_eq!(spec.inputs.len(), 1, "the page reads the tint input");
        let mut values = serde_json::Map::new();
        values.insert("tint".into(), json!("#ff0000"));
        let filled = spec.instantiate(&values).unwrap();
        assert_eq!(
            filled.layers[0].canvas.as_ref().unwrap().values["tint"],
            "#ff0000"
        );

        // The preview render reads the filled design back from the saved edit.
        let saved = MotionSpec::from_saved_with_media(
            &serde_json::to_value(&filled).unwrap(),
            |_| true,
            |_| false,
            |_| false,
        )
        .unwrap();
        assert_eq!(
            saved.layers[0].canvas.as_ref().unwrap().values["tint"],
            "#ff0000"
        );
        assert!(
            MotionSpec::from_answer(&serde_json::to_value(&filled).unwrap(), |_| true)
                .unwrap()
                .layers[0]
                .canvas
                .as_ref()
                .unwrap()
                .values
                .is_empty(),
            "an agent's own answer brings no values"
        );

        let directory = tempfile::tempdir().unwrap();
        render_spec(
            &saved,
            (320, 180),
            directory.path(),
            "out.mp4",
            &|_| None,
            &BrandKit::default(),
            &mut || Ok(()),
        )
        .unwrap();
        let frame_at = |at: &str| {
            let output = crate::quiet_command(crate::media_tools::ffmpeg())
                .args(["-v", "error", "-ss", at, "-i"])
                .arg(directory.path().join("out.mp4"))
                .args(["-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
                .launch_output()
                .unwrap();
            if output.stdout.is_empty() {
                let probe = crate::quiet_command(crate::media_tools::ffprobe())
                    .args(["-v", "error", "-count_frames", "-show_entries"])
                    .arg("format=duration,start_time:stream=codec_type,nb_read_frames,start_time")
                    .arg(directory.path().join("out.mp4"))
                    .launch_output()
                    .unwrap();
                panic!(
                    "no frame at {at}: {}\n{}{}",
                    String::from_utf8_lossy(&output.stderr),
                    String::from_utf8_lossy(&probe.stdout),
                    String::from_utf8_lossy(&probe.stderr)
                );
            }
            output.stdout
        };
        let pixel = |frame: &[u8], x: usize, y: usize| {
            let at = (y * 320 + x) * 3;
            [frame[at], frame[at + 1], frame[at + 2]]
        };
        let before = frame_at("0.2");
        assert!(pixel(&before, 80, 10)[0] < 60, "the layer starts at 0.5 s");
        let after = frame_at("1.8");
        let red = pixel(&after, 80, 10);
        assert!(
            red[0] > 200 && red[1] < 60,
            "the page drew with the value: {red:?}"
        );
        let outside = pixel(&after, 240, 10);
        assert!(
            outside[0] < 60,
            "the box covers the left half only: {outside:?}"
        );
    }

    #[test]
    fn stored_animations_keep_their_shape_without_new_effects() {
        let spec = MotionSpec::from_answer(&answer(), |_| true).unwrap();
        let saved = serde_json::to_value(&spec).unwrap();
        for key in ["atmosphere", "lightColor", "film"] {
            assert!(saved.get(key).is_none(), "{key}");
        }
        for layer in saved["layers"].as_array().unwrap() {
            for key in ["accent", "glow", "count", "tilt"] {
                assert!(layer.get(key).is_none(), "{key}");
            }
        }
        assert_eq!(serde_json::from_value::<MotionSpec>(saved).unwrap(), spec);
    }

    #[test]
    fn the_schema_offers_light_depth_and_type_effects() {
        let schema = spec_schema(&[]);
        let layer = &schema["properties"]["layers"]["items"];
        assert_eq!(
            layer["properties"]["type"]["enum"],
            json!(["text", "box", "image", "light", "spark"])
        );
        let motions = layer["properties"]["enter"]["enum"].as_array().unwrap();
        assert!(motions.contains(&json!("words")) && motions.contains(&json!("grow")));
        for key in ["accent", "glow", "count", "tilt"] {
            assert!(
                layer["required"].as_array().unwrap().contains(&json!(key)),
                "{key}"
            );
        }
        for key in ["atmosphere", "lightColor", "film"] {
            assert!(
                schema["required"].as_array().unwrap().contains(&json!(key)),
                "{key}"
            );
        }
    }

    #[test]
    fn effects_apply_only_to_the_layers_they_fit() {
        let layer = |kind: &str, extra: Value| {
            let mut base = json!({"type": kind, "text": null, "assetId": null, "x": 0.5, "y": 0.5,
                "width": 0.4, "height": 0.2, "size": 0.05, "color": "#FFFFFF", "bold": false,
                "opacity": 0.5, "start": 0, "end": 2, "enter": "fade", "exit": "none",
                "accent": "#FF8800", "glow": true, "count": true, "tilt": "back",
                "radius": 0.2, "shadow": true});
            base.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            base
        };
        let spec = MotionSpec::from_answer(
            &json!({"title": "Effects", "kind": "animation", "usage": "", "durationSeconds": 2,
                "background": "#000000", "atmosphere": "rays", "lightColor": "not a colour", "film": true,
                "layers": [
                    layer("text", json!({"text": "Up *37x*", "enter": "words", "exit": "grow"})),
                    layer("box", json!({"enter": "words"})),
                    layer("image", json!({"assetId": 3, "enter": "grow"})),
                    layer("light", json!({"text": "ignored"})),
                    layer("spark", json!({}))
                ]}),
            |_| true,
        )
        .unwrap();
        assert_eq!(spec.atmosphere, Atmosphere::Rays);
        assert!(spec.light_color.is_none() && spec.film);
        let [text, card, image, light, spark] = &spec.layers[..] else {
            panic!("all five layers stay");
        };
        assert_eq!((text.enter, text.exit), (Motion::Words, Motion::Fade));
        assert!(text.glow && text.count && text.accent.is_some() && text.tilt == Tilt::None);
        assert_eq!(text.radius, 0.0);
        assert_eq!(card.enter, Motion::Fade);
        assert!(card.glow && !card.count && card.accent.is_none() && card.tilt == Tilt::Back);
        assert_eq!(image.enter, Motion::Fade);
        assert!(!image.glow && image.tilt == Tilt::Back);
        assert!(light.text.is_none() && !light.glow && light.tilt == Tilt::None);
        assert!(!spark.shadow && spark.radius == 0.0);
    }

    #[test]
    fn light_depth_and_counting_text_render() {
        if crate::quiet_command(crate::media_tools::ffmpeg())
            .arg("-version")
            .launch_output()
            .is_err()
            || system_font("bold").is_none()
        {
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let layer = |extra: Value| {
            let mut base = json!({"type": "text", "text": null, "assetId": null, "x": 0.5,
                "y": 0.5, "width": 0.8, "height": 0.1, "size": 0.05, "color": "#F5F0EA",
                "bold": true, "opacity": 1, "start": 0, "end": 2, "enter": "fade", "exit": "none",
                "accent": null, "glow": false, "count": false, "tilt": "none"});
            base.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            base
        };
        let spec = MotionSpec::from_answer(
            &json!({"title": "Lit", "kind": "animation", "usage": "", "durationSeconds": 2,
                "background": "#0A0806", "atmosphere": "rays", "lightColor": "#FF7A2E", "film": true,
                "layers": [
                    layer(json!({"type": "light", "y": 0.45, "height": 0.3, "color": "#FF7A2E", "opacity": 0.4})),
                    layer(json!({"type": "box", "y": 0.45, "height": 0.25, "color": "#1C1512",
                        "radius": 0.1, "shadow": true, "tilt": "back", "glow": true, "enter": "rise"})),
                    layer(json!({"type": "box", "x": 0.2, "y": 0.62, "width": 0.08, "height": 0.1,
                        "color": "#FF7A2E", "enter": "grow"})),
                    layer(json!({"text": "$1,250", "y": 0.45, "size": 0.08, "count": true})),
                    layer(json!({"type": "spark", "x": 0.7, "y": 0.4, "color": "#FFB070"})),
                    layer(json!({"text": "Small habits *compound*", "y": 0.78, "accent": "#FF8A3D",
                        "glow": true, "enter": "words"}))
                ]}),
            |_| true,
        )
        .unwrap();
        render_spec(
            &spec,
            (360, 640),
            directory.path(),
            "out.mp4",
            &|_| None,
            &BrandKit::default(),
            &mut || Ok(()),
        )
        .unwrap();
        let frame = crate::quiet_command(crate::media_tools::ffmpeg())
            .args(["-v", "error", "-ss", "1.8", "-i"])
            .arg(directory.path().join("out.mp4"))
            .args(["-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
            .launch_output()
            .unwrap()
            .stdout;
        assert_eq!(frame.len(), 360 * 640 * 3);
        let brightness = |top: usize, bottom: usize| {
            let rows = &frame[top * 360 * 3..bottom * 360 * 3];
            rows.iter().map(|value| f64::from(*value)).sum::<f64>() / rows.len() as f64
        };
        // The rays light the top of the frame and fade before the lower third.
        assert!(brightness(0, 120) > brightness(560, 640) + 15.0);
        // The accent word glows in orange below the card.
        let accent = (470..530)
            .flat_map(|y| (0..360).map(move |x| (y * 360 + x) * 3))
            .filter(|at| frame[*at] > 180 && frame[at + 2] < 120)
            .count();
        assert!(accent > 50, "{accent}");
    }

    #[test]
    fn no_schema_offers_built_in_sounds() {
        for schema in [spec_schema(&[]), spec_schema_with_media(&[], &[], &[4])] {
            let layer = &schema["properties"]["layers"]["items"];
            assert!(layer["properties"].get("sound").is_none());
            assert!(
                !layer["required"]
                    .as_array()
                    .unwrap()
                    .contains(&json!("sound"))
            );
        }
        let offered = spec_schema_with_media(&[], &[], &[4]);
        assert!(
            offered["properties"]["layers"]["items"]["properties"]
                .get("soundAssetId")
                .is_some()
        );
    }

    #[test]
    fn stored_built_in_sounds_load_but_never_play() {
        // Box layers are drawn with FFmpeg while the command is built.
        if crate::quiet_command(crate::media_tools::ffmpeg())
            .arg("-version")
            .output()
            .is_err()
        {
            return;
        }
        let mut stored =
            serde_json::to_value(MotionSpec::from_answer(&answer(), |_| true).unwrap()).unwrap();
        stored["layers"][0]["sound"] = json!("whoosh");
        stored["layers"][1]["sound"] = json!("chime");
        let spec: MotionSpec = serde_json::from_value(stored).unwrap();
        assert_eq!(spec.layers[0].sound, Sound::Whoosh);
        let scratch = tempfile::tempdir().unwrap();
        let graph = |spec: &MotionSpec| {
            render_arguments(
                spec,
                160,
                90,
                scratch.path(),
                "out.mp4",
                &|id| {
                    Some(PathBuf::from(if id == 9 {
                        "/media/effect.wav"
                    } else {
                        "/media/image.png"
                    }))
                },
                &BrandKit::default(),
                None,
            )
            .unwrap()
            .join(" ")
        };
        let silent = graph(&spec);
        for generator in ["anoisesrc", "sine=", "aevalsrc"] {
            assert!(!silent.contains(generator), "{generator} in {silent}");
        }
        assert!(!silent.contains("[fx"), "{silent}");
        // A workspace sound effect still plays as its layer arrives.
        let mut with_effect = spec.clone();
        with_effect.layers[0].sound_asset_id = Some(9);
        let mixed = graph(&with_effect);
        assert!(
            mixed.contains("/media/effect.wav") && mixed.contains("[fx0]"),
            "{mixed}"
        );
    }

    #[test]
    fn answers_are_clamped_and_unknown_images_dropped() {
        let mut value = answer();
        value["durationSeconds"] = json!(90);
        value["layers"][1]["x"] = json!(4);
        let spec = MotionSpec::from_answer(&value, |id| id == 1).unwrap();
        assert_eq!(
            spec.duration_seconds, 90.0,
            "an animation lasts as long as it is designed"
        );
        assert_eq!(spec.layers.len(), 2, "the unknown image is dropped");
        assert_eq!(spec.layers[1].x, 1.0);
        value["background"] = json!("red; drop");
        assert!(MotionSpec::from_answer(&value, |_| true).is_err());
    }

    #[test]
    fn storyboards_caption_their_text_per_scene() {
        let spec = MotionSpec::from_answer(&answer(), |_| true).unwrap();
        let srt = storyboard_subtitles(&[spec.clone(), spec.clone()], &[]);
        assert_eq!(
            srt,
            "1\n00:00:00,000 --> 00:00:02,950\nSubscribe for more\n\n2\n00:00:03,000 --> 00:00:05,950\nSubscribe for more\n\n"
        );
        let spoken = storyboard_subtitles(&[spec.clone(), spec], &[None, Some("Hit subscribe.")]);
        assert!(spoken.ends_with("2\n00:00:03,000 --> 00:00:05,950\nHit subscribe.\n\n"));
    }

    #[test]
    fn text_wraps_to_the_layer_width() {
        assert_eq!(wrap("one two three four", 9), "one two\nthree\nfour");
        assert_eq!(wrap("abcdefghij", 4), "abcd\nefgh\nij");
        assert_eq!(clean_text("Top ↻ 90° ⬜🟥 ok", 50), "Top 90° ok");
    }

    fn clip_layer() -> Value {
        json!({"type": "video", "text": null, "assetId": 7, "x": 0.5, "y": 0.5, "width": 0.8,
               "height": 0.8, "size": 0.05, "color": "#2337B4", "bold": false, "opacity": 1,
               "start": 0.5, "end": 3, "enter": "fade", "exit": "none", "sound": "none",
               "align": "center", "radius": 0.05, "gradientTo": null, "shadow": true,
               "font": "body", "clipStart": 1,
               "zoom": [{"at": 2.2, "x": 0.9, "y": 0.1, "scale": 9},
                        {"at": 1.5, "x": 0.5, "y": 0.5, "scale": 1}]})
    }

    #[test]
    fn clip_layers_are_offered_only_with_clips() {
        let plain = spec_schema(&[1]);
        let layer = &plain["properties"]["layers"]["items"];
        assert!(layer["properties"].get("zoom").is_none());
        assert!(!layer["properties"]["type"].to_string().contains("video"));
        let offered = spec_schema_with_clips(&[1], &[7]);
        let layer = &offered["properties"]["layers"]["items"];
        assert!(layer["properties"]["type"].to_string().contains("video"));
        assert!(layer["properties"]["assetId"].to_string().contains('7'));
        let required = layer["required"].to_string();
        assert!(required.contains("clipStart") && required.contains("zoom"));
    }

    #[test]
    fn clip_layers_need_an_approved_clip_and_keep_tidy_camera_keys() {
        let mut value = answer();
        value["layers"] = json!([clip_layer()]);
        assert!(
            MotionSpec::from_answer(&value, |_| true).is_err(),
            "plain animations never play clips"
        );
        let spec = MotionSpec::from_answer_with_clips(&value, |_| false, |id| id == 7).unwrap();
        let layer = &spec.layers[0];
        assert_eq!(layer.kind, LayerType::Video);
        assert_eq!(layer.clip_start, 1.0);
        assert_eq!(layer.zoom.len(), 2);
        assert_eq!(layer.zoom[0].at, 1.5, "keys are sorted by time");
        assert_eq!(layer.zoom[1].scale, MAX_ZOOM, "zoom is capped");
        assert!(MotionSpec::from_answer_with_clips(&value, |_| true, |id| id == 8).is_err());
        let mut boxed = answer();
        boxed["layers"][0]["zoom"] = json!([{"at": 0, "x": 0, "y": 0, "scale": 2}]);
        boxed["layers"][0]["clipStart"] = json!(4);
        let spec = MotionSpec::from_answer_with_clips(&boxed, |_| true, |_| true).unwrap();
        assert!(spec.layers[0].zoom.is_empty() && spec.layers[0].clip_start == 0.0);
    }

    #[test]
    fn camera_keys_ease_between_values() {
        let keys = [
            ZoomKey {
                at: 1.0,
                x: 0.5,
                y: 0.5,
                scale: 1.0,
            },
            ZoomKey {
                at: 2.0,
                x: 0.5,
                y: 0.5,
                scale: 2.0,
            },
        ];
        assert_eq!(
            keyed(&keys, |key| key.scale),
            "if(lt(it,1.000),1.0000,if(lt(it,2.000),1.0000+(1.0000)*(1-cos(PI*(it-1.000)/1.000))/2,2.0000))"
        );
        assert_eq!(
            keyed(&keys[..1], |key| key.x),
            "if(lt(it,1.000),0.5000,0.5000)"
        );
    }

    #[test]
    fn consecutive_scenes_never_replay_a_clip() {
        let scene = |clip_start: f64, seconds: f64| {
            MotionSpec::from_answer_with_clips(
                &json!({"title": "Clip", "kind": "animation", "usage": "", "durationSeconds": seconds,
                    "background": "#FFFFFF", "backgroundTo": null, "layers": [clip_layer()]}),
                |_| false,
                |id| id == 7,
            )
            .map(|mut spec| {
                spec.layers[0].clip_start = clip_start;
                spec.layers[0].start = 0.0;
                spec.layers[0].end = seconds;
                spec
            })
            .unwrap()
        };
        let mut scenes = vec![
            scene(10.0, 7.5),
            scene(15.5, 9.0),
            scene(30.0, 2.0),
            scene(0.0, 2.0),
        ];
        continue_clips(&mut scenes);
        let starts: Vec<f64> = scenes
            .iter()
            .map(|scene| scene.layers[0].clip_start)
            .collect();
        assert_eq!(starts, [10.0, 17.5, 30.0, 32.0]);
    }

    #[test]
    fn continued_clips_keep_spotlights_on_their_moments() {
        let spec = |clip_start: f64, lights: Value| {
            let mut layer = clip_layer();
            layer["start"] = json!(0.0);
            layer["end"] = json!(8.0);
            layer["spotlight"] = lights;
            let mut spec = MotionSpec::from_answer_with_clips(
                &json!({"title": "Clip", "kind": "animation", "usage": "", "durationSeconds": 8.0,
                    "background": "#FFFFFF", "backgroundTo": null, "layers": [layer]}),
                |_| false,
                |id| id == 7,
            )
            .unwrap();
            spec.layers[0].clip_start = clip_start;
            spec.layers[0].start = 0.0;
            spec.layers[0].end = 8.0;
            spec
        };
        let light = |from: f64, to: f64| json!({"from": from, "to": to, "x": 0.5, "y": 0.5, "width": 0.4, "height": 0.3});
        let mut scenes = vec![
            spec(0.0, json!([])),
            spec(5.0, json!([light(1.0, 2.5), light(4.0, 7.0)])),
        ];
        continue_clips(&mut scenes);
        let layer = &scenes[1].layers[0];
        assert_eq!(layer.clip_start, 8.0);
        let lights: Vec<(f64, f64)> = layer.spotlight.iter().map(|l| (l.from, l.to)).collect();
        assert_eq!(lights, [(1.0, 4.0)]);
    }

    #[test]
    fn clip_layers_render_rounded_and_zoomed() {
        if crate::quiet_command(crate::media_tools::ffmpeg())
            .arg("-version")
            .launch_output()
            .is_err()
        {
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        // A clip whose top-right quarter is red and the rest green, so zooming in shows red.
        let clip = directory.path().join("clip.mp4");
        let made = crate::quiet_command(crate::media_tools::ffmpeg())
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=green:s=320x200:r=30:d=4",
                "-vf",
            ])
            .arg("drawbox=x=160:y=0:w=160:h=100:color=red:t=fill")
            .args(["-pix_fmt", "yuv420p", "-y"])
            .arg(&clip)
            .launch_status()
            .unwrap();
        assert!(made.success());
        let mut value = answer();
        value["durationSeconds"] = json!(3);
        value["layers"] = json!([clip_layer()]);
        let spec = MotionSpec::from_answer_with_clips(&value, |_| false, |_| true).unwrap();
        let resolve = |id: i64| (id == 7).then(|| clip.clone());
        render_spec(
            &spec,
            (640, 360),
            directory.path(),
            "out.mp4",
            &resolve,
            &BrandKit::default(),
            &mut || Ok(()),
        )
        .unwrap();
        let frame_at = |at: &str| {
            crate::quiet_command(crate::media_tools::ffmpeg())
                .args(["-v", "error", "-ss", at, "-i"])
                .arg(directory.path().join("out.mp4"))
                .args(["-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
                .launch_output()
                .unwrap()
                .stdout
        };
        let pixel = |frame: &[u8], x: usize, y: usize| {
            let at = (y * 640 + x) * 3;
            [frame[at], frame[at + 1], frame[at + 2]]
        };
        let before = frame_at("0.2");
        let empty = pixel(&before, 320, 180);
        assert!(
            empty[0] < 60 && empty[1] < 60,
            "the clip has not entered yet: {empty:?}"
        );
        let fitted = frame_at("1.2");
        // Fitted inside 512x288, the 16:10 clip is 460x288: green bottom-left, red top-right.
        let green = pixel(&fitted, 250, 250);
        assert!(green[1] > 90 && green[0] < 80, "{green:?}");
        let red = pixel(&fitted, 450, 100);
        assert!(red[0] > 150 && red[1] < 80, "{red:?}");
        // The rounded corner shows the background, not the clip.
        let corner = pixel(&fitted, 91, 37);
        assert!(corner[0] < 60 && corner[1] < 60, "{corner:?}");
        let zoomed = frame_at("2.5");
        let centre = pixel(&zoomed, 320, 180);
        assert!(
            centre[0] > 150 && centre[1] < 80,
            "zoomed into the red corner: {centre:?}"
        );
    }

    #[test]
    fn clip_layers_travel_along_their_path() {
        if crate::quiet_command(crate::media_tools::ffmpeg())
            .arg("-version")
            .launch_output()
            .is_err()
        {
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let clip = directory.path().join("clip.mp4");
        let made = crate::quiet_command(crate::media_tools::ffmpeg())
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=red:s=160x100:r=30:d=4",
            ])
            .args(["-pix_fmt", "yuv420p", "-y"])
            .arg(&clip)
            .launch_status()
            .unwrap();
        assert!(made.success());
        let mut layer = clip_layer();
        layer["zoom"] = json!([]);
        layer["radius"] = json!(0);
        layer["shadow"] = json!(false);
        layer["enter"] = json!("none");
        layer["start"] = json!(0);
        layer["width"] = json!(0.25);
        layer["height"] = json!(0.25);
        layer["path"] = json!([{"at": 2, "x": 0.5, "y": 0.25}, {"at": 1, "x": 0.5, "y": 0.75}]);
        let mut value = answer();
        value["durationSeconds"] = json!(3);
        value["layers"] = json!([layer]);
        let spec = MotionSpec::from_answer_with_clips(&value, |_| false, |_| true).unwrap();
        assert_eq!(
            spec.layers[0].path[0].at, 1.0,
            "path keys are sorted by time"
        );
        let resolve = |id: i64| (id == 7).then(|| clip.clone());
        render_spec(
            &spec,
            (640, 360),
            directory.path(),
            "out.mp4",
            &resolve,
            &BrandKit::default(),
            &mut || Ok(()),
        )
        .unwrap();
        let red_at = |at: &str, y: usize| {
            let frame = crate::quiet_command(crate::media_tools::ffmpeg())
                .args(["-v", "error", "-ss", at, "-i"])
                .arg(directory.path().join("out.mp4"))
                .args(["-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
                .launch_output()
                .unwrap()
                .stdout;
            let at = (y * 640 + 320) * 3;
            frame[at] > 150 && frame[at + 1] < 80
        };
        assert!(
            red_at("0.5", 270) && !red_at("0.5", 90),
            "holds the first key before it"
        );
        assert!(
            red_at("2.5", 90) && !red_at("2.5", 270),
            "settles on the last key"
        );
    }

    #[test]
    fn spotlights_dim_all_but_their_area() {
        if crate::quiet_command(crate::media_tools::ffmpeg())
            .arg("-version")
            .launch_output()
            .is_err()
        {
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let clip = directory.path().join("clip.mp4");
        let made = crate::quiet_command(crate::media_tools::ffmpeg())
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=0x40C040:s=320x200:r=30:d=4",
            ])
            .args(["-pix_fmt", "yuv420p", "-y"])
            .arg(&clip)
            .launch_status()
            .unwrap();
        assert!(made.success());
        let mut layer = clip_layer();
        layer["zoom"] = json!([]);
        layer["spotlight"] =
            json!([{"from": 0.8, "to": 2.8, "x": 0.25, "y": 0.5, "width": 0.4, "height": 0.8}]);
        let mut value = answer();
        value["durationSeconds"] = json!(3);
        value["layers"] = json!([layer]);
        let spec = MotionSpec::from_answer_with_clips(&value, |_| false, |_| true).unwrap();
        assert_eq!(spec.layers[0].spotlight.len(), 1);
        let mut handover = clip_layer();
        handover["spotlight"] = json!([
            {"from": 2.0, "to": 2.9, "x": 0.8, "y": 0.5, "width": 0.2, "height": 0.2},
            {"from": 0.5, "to": 1.9, "x": 0.2, "y": 0.5, "width": 0.2, "height": 0.2}]);
        let mut handed = answer();
        handed["durationSeconds"] = json!(3);
        handed["layers"] = json!([handover]);
        let lights = MotionSpec::from_answer_with_clips(&handed, |_| false, |_| true)
            .unwrap()
            .layers[0]
            .spotlight
            .clone();
        assert_eq!(
            (lights[0].from, lights[0].to),
            (0.5, 2.0 + SPOTLIGHT_EASE),
            "fades overlap"
        );
        assert_eq!((lights[1].from, lights[1].to), (2.0, 2.9));
        let resolve = |id: i64| (id == 7).then(|| clip.clone());
        render_spec(
            &spec,
            (640, 360),
            directory.path(),
            "out.mp4",
            &resolve,
            &BrandKit::default(),
            &mut || Ok(()),
        )
        .unwrap();
        let frame = crate::quiet_command(crate::media_tools::ffmpeg())
            .args(["-v", "error", "-ss", "2.0", "-i"])
            .arg(directory.path().join("out.mp4"))
            .args(["-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
            .launch_output()
            .unwrap()
            .stdout;
        let green = |x: usize, y: usize| frame[(y * 640 + x) * 3 + 1];
        // The 460 x 288 clip starts at x 90; the spotlight covers x 113 to 297.
        assert!(green(205, 180) > 150, "lit: {}", green(205, 180));
        assert!(green(450, 180) < 100, "dimmed: {}", green(450, 180));
    }

    #[test]
    fn a_clip_started_past_its_end_holds_its_last_frame() {
        if crate::quiet_command(crate::media_tools::ffmpeg())
            .arg("-version")
            .launch_output()
            .is_err()
        {
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let clip = directory.path().join("clip.mp4");
        let made = crate::quiet_command(crate::media_tools::ffmpeg())
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=0x40C040:s=320x200:r=30:d=2",
            ])
            .args(["-pix_fmt", "yuv420p", "-y"])
            .arg(&clip)
            .launch_status()
            .unwrap();
        assert!(made.success());
        let mut layer = clip_layer();
        layer["zoom"] = json!([]);
        let mut value = answer();
        value["durationSeconds"] = json!(2);
        value["layers"] = json!([layer]);
        let mut spec = MotionSpec::from_answer_with_clips(&value, |_| false, |_| true).unwrap();
        spec.layers[0].clip_start = 5.0;
        spec.layers[0].start = 0.0;
        spec.layers[0].end = 2.0;
        let resolve = |id: i64| (id == 7).then(|| clip.clone());
        render_spec(
            &spec,
            (640, 360),
            directory.path(),
            "out.mp4",
            &resolve,
            &BrandKit::default(),
            &mut || Ok(()),
        )
        .unwrap();
        let frame = crate::quiet_command(crate::media_tools::ffmpeg())
            .args(["-v", "error", "-ss", "1.0", "-i"])
            .arg(directory.path().join("out.mp4"))
            .args(["-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
            .launch_output()
            .unwrap()
            .stdout;
        let at = (180 * 640 + 320) * 3;
        assert!(
            frame[at + 1] > 150 && frame[at] < 120,
            "the clip's last frame is held: {:?}",
            &frame[at..at + 3]
        );
    }

    #[test]
    fn rounded_gradient_boxes_and_backgrounds_render() {
        if crate::quiet_command(crate::media_tools::ffmpeg())
            .arg("-version")
            .launch_output()
            .is_err()
            || system_font("bold").is_none()
        {
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let spec = MotionSpec::from_answer(
            &json!({
                "title": "Card", "kind": "animation", "usage": "", "durationSeconds": 2,
                "background": "#000000", "backgroundTo": "#FFFFFF",
                "layers": [
                    {"type": "box", "text": null, "assetId": null, "x": 0.5, "y": 0.5, "width": 0.5,
                     "height": 0.4, "size": 0.05, "color": "#FF0000", "bold": false, "opacity": 1,
                     "start": 0, "end": 2, "enter": "none", "exit": "none", "sound": "none",
                     "align": "center", "radius": 0.3, "gradientTo": "#0000FF", "shadow": true},
                    {"type": "text", "text": "Left", "assetId": null, "x": 0.5, "y": 0.15,
                     "width": 0.8, "height": 0.1, "size": 0.08, "color": "#00FF00", "bold": true,
                     "opacity": 1, "start": 0, "end": 2, "enter": "none", "exit": "none",
                     "sound": "none", "align": "left", "radius": 0.2, "gradientTo": "#123456",
                     "shadow": true}
                ]
            }),
            |_| true,
        )
        .unwrap();
        assert_eq!(spec.layers[1].radius, 0.0);
        assert!(spec.layers[1].gradient_to.is_none() && !spec.layers[1].shadow);
        render_spec(
            &spec,
            (640, 360),
            directory.path(),
            "out.mp4",
            &|_| None,
            &BrandKit::default(),
            &mut || Ok(()),
        )
        .unwrap();
        let frame = crate::quiet_command(crate::media_tools::ffmpeg())
            .args(["-v", "error", "-ss", "1", "-i"])
            .arg(directory.path().join("out.mp4"))
            .args(["-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
            .launch_output()
            .unwrap()
            .stdout;
        let pixel = |x: usize, y: usize| {
            let at = (y * 640 + x) * 3;
            [frame[at], frame[at + 1], frame[at + 2]]
        };
        let near = |value: [u8; 3], expected: [u8; 3]| {
            value.iter().zip(expected).all(|(a, b)| a.abs_diff(b) < 48)
        };
        assert!(near(pixel(3, 357), [10, 10, 10]) || pixel(3, 357)[0] < 140);
        assert!(pixel(636, 356)[0] > 200, "{:?}", pixel(636, 356));
        // The box's rounded corner shows the background; its body shows the gradient.
        let corner = pixel(163, 111);
        assert!(corner[0] < 100 && corner[2] < 100, "{corner:?}");
        let body = pixel(320, 180);
        assert!(body[0] > 80 && body[2] > 80 && body[1] < 60, "{body:?}");
        // Left-aligned text starts near the layer's left edge.
        let green = (60..200).any(|x| {
            (40..80).any(|y| {
                let [r, g, b] = pixel(x, y);
                g > 180 && r < 100 && b < 100
            })
        });
        assert!(green);
    }

    #[test]
    fn shaped_overlays_take_their_own_inputs_over_footage() {
        if crate::quiet_command(crate::media_tools::ffmpeg())
            .arg("-version")
            .launch_output()
            .is_err()
            || system_font("bold").is_none()
        {
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let spec = MotionSpec::from_answer(
            &json!({
                "title": "Lower third", "kind": "animation", "usage": "", "durationSeconds": 2,
                "background": "#000000", "backgroundTo": null,
                "layers": [{"type": "box", "text": null, "assetId": null, "x": 0.5, "y": 0.8,
                    "width": 0.6, "height": 0.2, "size": 0.05, "color": "#FF00FF", "bold": false,
                    "opacity": 1, "start": 0, "end": 2, "enter": "none", "exit": "none",
                    "sound": "none", "align": "center", "radius": 0.2, "gradientTo": null,
                    "shadow": true}]
            }),
            |_| true,
        )
        .unwrap();
        let (mut graph, mut inputs) = (String::new(), Vec::new());
        let mut drawn = "0:v".to_owned();
        for (number, at) in [0.0, 0.5].into_iter().enumerate() {
            let first = 1 + inputs.iter().filter(|arg| *arg == "-i").count();
            drawn = overlay_graph(
                &spec,
                (320, 180),
                directory.path(),
                &format!("o{number}"),
                at,
                &drawn,
                (first, 0..spec.layers.len()),
                &mut graph,
                &mut inputs,
                &|_| None,
                &BrandKit::default(),
            )
            .unwrap();
        }
        assert_eq!(inputs.iter().filter(|arg| *arg == "-i").count(), 2);
        graph.push_str(&format!("[{drawn}]null[video]"));
        let frame = crate::quiet_command(crate::media_tools::ffmpeg())
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=0x404040:s=320x180:d=2:r=30",
            ])
            .args(&inputs)
            .args([
                "-filter_complex",
                &graph,
                "-map",
                "[video]",
                "-ss",
                "1",
                "-frames:v",
                "1",
            ])
            .args(["-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
            .current_dir(directory.path())
            .launch_output()
            .unwrap();
        assert!(
            frame.status.success(),
            "{}",
            String::from_utf8_lossy(&frame.stderr)
        );
        let at = (144 * 320 + 160) * 3;
        let [r, g, b] = [frame.stdout[at], frame.stdout[at + 1], frame.stdout[at + 2]];
        assert!(r > 200 && g < 60 && b > 200, "{r} {g} {b}");
    }

    #[test]
    fn renders_a_spec_with_ffmpeg() {
        if crate::quiet_command(crate::media_tools::ffmpeg())
            .arg("-version")
            .launch_output()
            .is_err()
            || system_font("bold").is_none()
        {
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let image = directory.path().join("logo.png");
        let made = crate::quiet_command(crate::media_tools::ffmpeg())
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=yellow:s=64x64",
                "-frames:v",
                "1",
            ])
            .arg(&image)
            .launch_status()
            .unwrap();
        assert!(made.success());
        let spec = MotionSpec::from_answer(&answer(), |_| true).unwrap();
        let resolve = |_| Some(image.clone());
        render_spec(
            &spec,
            (320, 180),
            directory.path(),
            "out.mp4",
            &resolve,
            &BrandKit::default(),
            &mut || Ok(()),
        )
        .unwrap();
        render_thumbnail(
            directory.path(),
            "out.mp4",
            spec.duration_seconds,
            "thumb.png",
        )
        .unwrap();
        let duration =
            crate::source_transcripts::media_duration(&directory.path().join("out.mp4")).unwrap();
        assert!((duration - 3.0).abs() < 0.2, "{duration}");
        assert!(directory.path().join("thumb.png").is_file());

        // A layer's sound-effect file plays as the layer arrives, cut after a few seconds.
        let effect = directory.path().join("effect.wav");
        let made = crate::quiet_command(crate::media_tools::ffmpeg())
            .args(["-v", "error", "-f", "lavfi", "-i", "sine=f=300:d=6"])
            .arg(&effect)
            .launch_status()
            .unwrap();
        assert!(made.success());
        let mut value = answer();
        value["layers"][0]["sound"] = json!("none");
        value["layers"][0]["soundAssetId"] = json!(9);
        value["layers"][0]["start"] = json!(0);
        value["durationSeconds"] = json!(6);
        let spec =
            MotionSpec::from_answer_with_media(&value, |_| true, |_| false, |id| id == 9).unwrap();
        assert_eq!(spec.layers[0].sound_asset_id, Some(9));
        let resolve = |id| {
            (id == 9)
                .then(|| effect.clone())
                .or_else(|| Some(image.clone()))
        };
        render_spec(
            &spec,
            (160, 90),
            directory.path(),
            "effect.mp4",
            &resolve,
            &BrandKit::default(),
            &mut || Ok(()),
        )
        .unwrap();
        let level = |from: f64| {
            let report = crate::quiet_command(crate::media_tools::ffmpeg())
                .args(["-v", "info", "-ss", &from.to_string(), "-t", "0.5", "-i"])
                .arg(directory.path().join("effect.mp4"))
                .args(["-af", "volumedetect", "-vn", "-f", "null", "-"])
                .launch_output()
                .unwrap();
            String::from_utf8_lossy(&report.stderr)
                .lines()
                .find_map(|line| line.split("max_volume: ").nth(1))
                .and_then(|value| value.trim_end_matches(" dB").parse::<f64>().ok())
                .unwrap_or(-91.0)
        };
        assert!(level(1.0) > -30.0, "the effect plays");
        assert!(
            level(5.0) > -30.0,
            "the effect plays to its end, past a few seconds"
        );
    }

    #[test]
    fn typed_text_appears_one_character_at_a_time() {
        if crate::quiet_command(crate::media_tools::ffmpeg())
            .arg("-version")
            .launch_output()
            .is_err()
        {
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let mut value = answer();
        value["durationSeconds"] = json!(3);
        value["background"] = json!("#000000");
        value["layers"] = json!([{"type": "text", "text": "MMMMMMMMMMMMMMMMMMMMMMMMMMMMMMMM",
            "assetId": null, "x": 0.5, "y": 0.5, "width": 0.95, "height": 0.2, "size": 0.05,
            "color": "#FFFFFF", "bold": true, "opacity": 1, "start": 0.5, "end": 3,
            "enter": "type", "exit": "none", "align": "left", "radius": 0, "gradientTo": null,
            "shadow": false, "font": "heading", "accent": null, "glow": false, "count": false,
            "tilt": "none", "fitText": null}]);
        let spec = MotionSpec::from_answer(&value, |_| true).unwrap();
        assert_eq!(spec.layers[0].enter, Motion::Type);
        let resolve = |_: i64| None;
        render_spec(
            &spec,
            (640, 360),
            directory.path(),
            "out.mp4",
            &resolve,
            &BrandKit::default(),
            &mut || Ok(()),
        )
        .unwrap();
        // The share of the text row that is lit grows as the characters arrive.
        let lit = |at: &str| {
            let frame = crate::quiet_command(crate::media_tools::ffmpeg())
                .args(["-v", "error", "-ss", at, "-i"])
                .arg(directory.path().join("out.mp4"))
                .args(["-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "gray", "-"])
                .launch_output()
                .unwrap()
                .stdout;
            let columns: Vec<bool> = (0..640)
                .map(|x| (160..200).any(|y| frame[y * 640 + x] > 128))
                .collect();
            columns.iter().rposition(|&on| on).unwrap_or(0)
        };
        let (early, middle, late) = (lit("0.3"), lit("0.95"), lit("2.5"));
        assert_eq!(early, 0, "nothing is typed before the layer starts");
        assert!(middle > 40 && middle + 120 < late, "{middle} then {late}");
    }

    #[test]
    fn reveal_and_wipe_uncover_text_over_time() {
        if crate::quiet_command(crate::media_tools::ffmpeg())
            .arg("-version")
            .launch_output()
            .is_err()
            || system_font("bold").is_none()
        {
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        for motion in ["reveal", "wipe"] {
            let spec = MotionSpec::from_answer(
                &json!({
                    "title": "Headline", "kind": "animation", "usage": "", "durationSeconds": 2,
                    "background": "#000000", "backgroundTo": null,
                    "layers": [{"type": "text", "text": "Arrumo makes it", "assetId": null,
                        "x": 0.5, "y": 0.5, "width": 0.9, "height": 0.2, "size": 0.2,
                        "color": "#FFFFFF", "bold": true, "opacity": 1, "start": 0.2, "end": 2,
                        "enter": motion, "exit": "none", "sound": "none", "align": "left",
                        "radius": 0, "gradientTo": null, "shadow": false, "font": "heading"}]
                }),
                |_| true,
            )
            .unwrap();
            let name = format!("{motion}.mp4");
            render_spec(
                &spec,
                (320, 180),
                directory.path(),
                &name,
                &|_| None,
                &BrandKit::default(),
                &mut || Ok(()),
            )
            .unwrap();
            let brightness = |at: f64| {
                let frame = crate::quiet_command(crate::media_tools::ffmpeg())
                    .args(["-v", "error", "-ss", &at.to_string(), "-i"])
                    .arg(directory.path().join(&name))
                    .args([
                        "-frames:v",
                        "1",
                        "-vf",
                        "format=gray",
                        "-f",
                        "rawvideo",
                        "-",
                    ])
                    .launch_output()
                    .unwrap()
                    .stdout;
                frame.iter().map(|&value| u64::from(value)).sum::<u64>()
            };
            let (before, during, after) = (brightness(0.1), brightness(0.3), brightness(1.8));
            assert!(
                before < during && during < after,
                "{motion}: {before} {during} {after}"
            );
        }
    }

    #[test]
    fn boxes_may_be_hairlines_but_text_keeps_room_to_wrap() {
        let mut value = answer();
        value["layers"][0]["type"] = json!("box");
        value["layers"][0]["width"] = json!(0.001);
        value["layers"][0]["height"] = json!(0.0005);
        let spec = MotionSpec::from_answer(&value, |_| true).unwrap();
        assert_eq!(spec.layers[0].width, 0.001);
        assert_eq!(spec.layers[0].height, 0.001);
        value["layers"][0]["type"] = json!("text");
        let spec = MotionSpec::from_answer(&value, |_| true).unwrap();
        assert!(spec.layers[0].width >= 0.02);
        assert!(spec.layers[0].height >= 0.005);
    }

    #[test]
    fn layers_keep_only_offered_sound_effects() {
        let mut value = answer();
        value["layers"][0]["sound"] = json!("chime");
        value["layers"][0]["soundAssetId"] = json!(4);
        let refused =
            MotionSpec::from_answer_with_media(&value, |_| true, |_| false, |_| false).unwrap();
        assert_eq!(refused.layers[0].sound_asset_id, None);
        assert_eq!(
            refused.layers[0].sound,
            Sound::None,
            "built-in sounds are never kept"
        );
        let kept =
            MotionSpec::from_answer_with_media(&value, |_| true, |_| false, |id| id == 4).unwrap();
        assert_eq!(kept.layers[0].sound_asset_id, Some(4));
        assert_eq!(kept.layers[0].sound, Sound::None);
        // Plain animations never carry a sound-effect file.
        let plain = MotionSpec::from_answer(&value, |_| true).unwrap();
        assert_eq!(plain.layers[0].sound_asset_id, None);
    }

    #[test]
    fn text_wraps_by_its_measured_width() {
        let ten = |line: &str| line.chars().count() as f64 * 10.0;
        let wrapped = wrap_measured("Brilliant ideas ready now", 100.0, ten);
        assert_eq!(wrapped, "Brilliant\nideas\nready now");
        assert!(wrapped.lines().all(|line| ten(line) <= 100.0));
        assert_eq!(
            wrap_measured("Supercalifragilistic", 100.0, ten),
            "Supercalif\nragilistic"
        );
        let Some(face) = [
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/TTF/DejaVuSans.ttf",
        ]
        .iter()
        .find_map(|path| TextFont::load(Path::new(path))) else {
            return;
        };
        assert!(face.width("iii", 80.0) < face.width("WWW", 80.0));
        let line_box = face.line_box(80.0);
        assert!((80.0..100.0).contains(&line_box), "{line_box}");
    }
}

#[cfg(test)]
mod fit_tests {
    use super::*;

    fn card(text: &str) -> MotionSpec {
        serde_json::from_value(serde_json::json!({
            "title": "Card", "kind": "animation", "usage": "", "durationSeconds": 3.0, "background": "#101010",
            "layers": [
                {"type": "box", "text": null, "assetId": null, "x": 0.5, "y": 0.5, "width": 0.5, "height": 0.14,
                 "size": 0.05, "color": "#2537B8", "bold": false, "opacity": 1.0, "start": 0.0, "end": 3.0,
                 "enter": "fade", "exit": "fade", "fitText": 1},
                {"type": "text", "text": text, "assetId": null, "x": 0.5, "y": 0.5, "width": 0.4, "height": 0.1,
                 "size": 0.05, "color": "#FFFFFF", "bold": true, "opacity": 1.0, "start": 0.0, "end": 3.0,
                 "enter": "fade", "exit": "fade"}
            ]
        }))
        .unwrap()
    }

    #[test]
    fn a_card_grows_for_long_text_and_keeps_its_size_for_short() {
        let directory = tempfile::tempdir().unwrap();
        let fonts = BrandKit::default();
        let target = LayerTarget {
            width: 1280,
            height: 720,
            directory: directory.path(),
            prefix: "",
            shift: 0.0,
            length: 3.0,
            fonts: &fonts,
            layers: 0..1,
        };
        let short = target.fitted_heights(&card("Open the app"));
        assert_eq!(short[0], Some(0.14), "one line fits the card as designed");
        assert_eq!(short[1], None);
        let long = target.fitted_heights(&card(
            "Open the settings, choose the workspace you want to export and press the export button",
        ));
        assert!(long[0].unwrap() > 0.2, "{long:?}");
    }

    #[test]
    fn agents_fitting_a_box_to_a_dropped_or_wrong_layer_are_ignored() {
        let mut answer = serde_json::to_value(card("Hi")).unwrap();
        answer["layers"][0]["fitText"] = serde_json::json!(0);
        let spec = MotionSpec::from_answer(&answer, |_| false).unwrap();
        assert_eq!(spec.layers[0].fit_text, None, "a box can't fit itself");

        let mut answer = serde_json::to_value(card("Hi")).unwrap();
        let blank = serde_json::json!({"type": "text", "text": " ", "assetId": null, "x": 0.5, "y": 0.5,
            "width": 0.4, "height": 0.1, "size": 0.05, "color": "#FFFFFF", "bold": false, "opacity": 1.0,
            "start": 0.0, "end": 3.0, "enter": "fade", "exit": "fade"});
        answer["layers"].as_array_mut().unwrap().insert(0, blank);
        answer["layers"][1]["fitText"] = serde_json::json!(2);
        let spec = MotionSpec::from_answer(&answer, |_| false).unwrap();
        assert_eq!(
            spec.layers[0].fit_text,
            Some(1),
            "indices follow the layers that stay"
        );
    }
}
