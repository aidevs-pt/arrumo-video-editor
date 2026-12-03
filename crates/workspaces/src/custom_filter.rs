//! A custom picture effect the agent writes as a chain of FFmpeg filters, for looks the built-in
//! effects lack. The agent names filters and options; Arrumo checks every name against an
//! allowlist of picture-only filters that read and write no files, keeps option values to a small
//! character set, quotes and escapes them itself, and normalises size, shape and frame rate after
//! the chain. A chain is tried on a few frames before it is kept and again on the cut's source
//! before it renders; one that fails is left out and the cut renders without it.

use std::{
    path::Path,
    process::Stdio,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const MAX_STEPS: usize = 6;
const MAX_OPTIONS: usize = 12;
const MAX_VALUE: usize = 300;
const MAX_PURPOSE: usize = 200;
/// How long a trial on a few frames may take before the chain counts as too slow.
const TRIAL_TIME: Duration = Duration::from_secs(20);
const TRIAL_FRAMES: u32 = 3;

/// Filters the agent may use and their options, from the bundled FFmpeg build: one picture in and
/// one out, frame for frame. Options that read or write files (`psfile`, `plot`) and filters that
/// keep many frames in memory are left out.
const ALLOWED: &[(&str, &[&str])] = &[
    ("avgblur", &["sizeX", "planes", "sizeY"]),
    ("bilateral", &["sigmaS", "sigmaR", "planes"]),
    (
        "boxblur",
        &[
            "luma_radius",
            "lr",
            "luma_power",
            "lp",
            "chroma_radius",
            "cr",
            "chroma_power",
            "cp",
            "alpha_radius",
            "ar",
            "alpha_power",
            "ap",
        ],
    ),
    ("cas", &["strength", "planes"]),
    (
        "chromanr",
        &[
            "thres", "sizew", "sizeh", "stepw", "steph", "threy", "threu", "threv", "distance",
        ],
    ),
    ("chromashift", &["cbh", "cbv", "crh", "crv", "edge"]),
    (
        "colorbalance",
        &["rs", "gs", "bs", "rm", "gm", "bm", "rh", "gh", "bh", "pl"],
    ),
    (
        "colorchannelmixer",
        &[
            "rr", "rg", "rb", "ra", "gr", "gg", "gb", "ga", "br", "bg", "bb", "ba", "ar", "ag",
            "ab", "aa", "pc", "pa",
        ],
    ),
    (
        "colorcontrast",
        &["rc", "gm", "by", "rcw", "gmw", "byw", "pl"],
    ),
    (
        "colorcorrect",
        &["rl", "bl", "rh", "bh", "saturation", "analyze"],
    ),
    ("colorize", &["hue", "saturation", "lightness", "mix"]),
    (
        "colorlevels",
        &[
            "rimin", "gimin", "bimin", "aimin", "rimax", "gimax", "bimax", "aimax", "romin",
            "gomin", "bomin", "aomin", "romax", "gomax", "bomax", "aomax", "preserve",
        ],
    ),
    ("colortemperature", &["temperature", "mix", "pl"]),
    (
        "convolution",
        &[
            "0m", "1m", "2m", "3m", "0rdiv", "1rdiv", "2rdiv", "3rdiv", "0bias", "1bias", "2bias",
            "3bias", "0mode", "1mode", "2mode", "3mode",
        ],
    ),
    (
        "curves",
        &[
            "preset", "master", "m", "red", "r", "green", "g", "blue", "b", "all", "interp",
        ],
    ),
    ("dblur", &["angle", "radius", "planes"]),
    (
        "deband",
        &[
            "1thr",
            "2thr",
            "3thr",
            "4thr",
            "range",
            "r",
            "direction",
            "d",
            "blur",
            "b",
            "coupling",
            "c",
        ],
    ),
    (
        "dilation",
        &[
            "coordinates",
            "threshold0",
            "threshold1",
            "threshold2",
            "threshold3",
        ],
    ),
    (
        "drawbox",
        &[
            "x",
            "y",
            "width",
            "w",
            "height",
            "h",
            "color",
            "c",
            "thickness",
            "t",
            "replace",
        ],
    ),
    (
        "drawgrid",
        &[
            "x",
            "y",
            "width",
            "w",
            "height",
            "h",
            "color",
            "c",
            "thickness",
            "t",
            "replace",
        ],
    ),
    ("edgedetect", &["high", "low", "mode", "planes"]),
    (
        "eq",
        &[
            "contrast",
            "brightness",
            "saturation",
            "gamma",
            "gamma_r",
            "gamma_g",
            "gamma_b",
            "gamma_weight",
            "eval",
        ],
    ),
    (
        "erosion",
        &[
            "coordinates",
            "threshold0",
            "threshold1",
            "threshold2",
            "threshold3",
        ],
    ),
    ("exposure", &["exposure", "black"]),
    (
        "fftfilt",
        &[
            "dc_Y", "dc_U", "dc_V", "weight_Y", "weight_U", "weight_V", "eval",
        ],
    ),
    (
        "fillborders",
        &["left", "right", "top", "bottom", "mode", "color"],
    ),
    ("gblur", &["sigma", "steps", "planes", "sigmaV"]),
    (
        "geq",
        &[
            "lum_expr",
            "lum",
            "cb_expr",
            "cb",
            "cr_expr",
            "cr",
            "alpha_expr",
            "a",
            "red_expr",
            "r",
            "green_expr",
            "g",
            "blue_expr",
            "b",
            "interpolation",
            "i",
        ],
    ),
    ("gradfun", &["strength", "radius"]),
    ("grayworld", &[]),
    ("hflip", &[]),
    (
        "hqdn3d",
        &["luma_spatial", "chroma_spatial", "luma_tmp", "chroma_tmp"],
    ),
    ("hue", &["h", "s", "H", "b"]),
    (
        "huesaturation",
        &[
            "hue",
            "saturation",
            "intensity",
            "colors",
            "strength",
            "rw",
            "gw",
            "bw",
            "lightness",
        ],
    ),
    ("kirsch", &["planes", "scale", "delta"]),
    ("lagfun", &["decay", "planes"]),
    ("lenscorrection", &["cx", "cy", "k1", "k2", "i", "fc"]),
    ("limiter", &["min", "max", "planes"]),
    (
        "lutrgb",
        &["c0", "c1", "c2", "c3", "y", "u", "v", "r", "g", "b", "a"],
    ),
    (
        "lutyuv",
        &["c0", "c1", "c2", "c3", "y", "u", "v", "r", "g", "b", "a"],
    ),
    ("median", &["radius", "planes", "radiusV", "percentile"]),
    ("monochrome", &["cb", "cr", "size", "high"]),
    ("negate", &["components", "negate_alpha"]),
    (
        "noise",
        &[
            "all_seed",
            "all_strength",
            "alls",
            "all_flags",
            "allf",
            "c0_seed",
            "c0_strength",
            "c0s",
            "c0_flags",
            "c0f",
            "c1_seed",
            "c1_strength",
            "c1s",
            "c1_flags",
            "c1f",
            "c2_seed",
            "c2_strength",
            "c2s",
            "c2_flags",
            "c2f",
            "c3_seed",
            "c3_strength",
            "c3s",
            "c3_flags",
            "c3f",
        ],
    ),
    (
        "normalize",
        &[
            "blackpt",
            "whitept",
            "smoothing",
            "independence",
            "strength",
        ],
    ),
    (
        "perspective",
        &[
            "x0",
            "y0",
            "x1",
            "y1",
            "x2",
            "y2",
            "x3",
            "y3",
            "interpolation",
            "sense",
            "eval",
        ],
    ),
    (
        "pixelize",
        &["width", "w", "height", "h", "mode", "m", "planes", "p"],
    ),
    ("prewitt", &["planes", "scale", "delta"]),
    (
        "pseudocolor",
        &[
            "c0", "c1", "c2", "c3", "index", "i", "preset", "p", "opacity",
        ],
    ),
    (
        "rgbashift",
        &["rh", "rv", "gh", "gv", "bh", "bv", "ah", "av", "edge"],
    ),
    ("roberts", &["planes", "scale", "delta"]),
    (
        "rotate",
        &[
            "angle",
            "a",
            "out_w",
            "ow",
            "out_h",
            "oh",
            "fillcolor",
            "c",
            "bilinear",
        ],
    ),
    ("scharr", &["planes", "scale", "delta"]),
    (
        "scroll",
        &["horizontal", "h", "vertical", "v", "hpos", "vpos"],
    ),
    (
        "selectivecolor",
        &[
            "correction_method",
            "reds",
            "yellows",
            "greens",
            "cyans",
            "blues",
            "magentas",
            "whites",
            "neutrals",
            "blacks",
        ],
    ),
    ("shear", &["shx", "shy", "fillcolor", "c", "interp"]),
    (
        "smartblur",
        &[
            "luma_radius",
            "lr",
            "luma_strength",
            "ls",
            "luma_threshold",
            "lt",
            "chroma_radius",
            "cr",
            "chroma_strength",
            "cs",
            "chroma_threshold",
            "ct",
            "alpha_radius",
            "ar",
            "alpha_strength",
            "as",
            "alpha_threshold",
            "at",
        ],
    ),
    ("sobel", &["planes", "scale", "delta"]),
    ("swapuv", &[]),
    (
        "unsharp",
        &[
            "luma_msize_x",
            "lx",
            "luma_msize_y",
            "ly",
            "luma_amount",
            "la",
            "chroma_msize_x",
            "cx",
            "chroma_msize_y",
            "cy",
            "chroma_amount",
            "ca",
            "alpha_msize_x",
            "ax",
            "alpha_msize_y",
            "ay",
            "alpha_amount",
            "aa",
        ],
    ),
    ("vflip", &[]),
    (
        "vibrance",
        &[
            "intensity",
            "rbal",
            "gbal",
            "bbal",
            "rlum",
            "glum",
            "blum",
            "alternate",
        ],
    ),
    (
        "vignette",
        &["angle", "a", "x0", "y0", "mode", "eval", "dither", "aspect"],
    ),
];

/// One filter of the chain with its options, in order.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct Step {
    pub filter: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct Custom {
    pub steps: Vec<Step>,
    /// What the agent meant the effect to do, shown when it is left out.
    #[serde(default)]
    pub purpose: String,
}

fn allowed_options(filter: &str) -> Option<&'static [&'static str]> {
    ALLOWED
        .iter()
        .find(|(name, _)| *name == filter)
        .map(|(_, options)| *options)
}

/// A value FFmpeg reads as a number, a name, a colour or an expression, and nothing else: no
/// quotes, backslashes, separators or brackets that could end the option or the filter.
fn plain_value(value: &str) -> bool {
    !value.trim().is_empty()
        && value.len() <= MAX_VALUE
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || " _.+-*/(),^#@".contains(c))
}

/// The chain the agent wrote, if every filter, option and value is allowed; otherwise why not.
pub(crate) fn from_answer(answer: &Value) -> Result<Option<Custom>, String> {
    if answer.is_null() {
        return Ok(None);
    }
    let steps = answer["filters"].as_array().ok_or("it lists no filters")?;
    if steps.is_empty() {
        return Ok(None);
    }
    if steps.len() > MAX_STEPS {
        return Err(format!("it has more than {MAX_STEPS} filters"));
    }
    let steps = steps
        .iter()
        .map(|step| {
            let filter = step["filter"].as_str().unwrap_or_default();
            let allowed = allowed_options(filter)
                .ok_or_else(|| format!("the filter {filter:?} is not allowed"))?;
            let options = step["options"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default();
            if options.len() > MAX_OPTIONS {
                return Err(format!("{filter} has more than {MAX_OPTIONS} options"));
            }
            let options = options
                .iter()
                .map(|option| {
                    let name = option["name"].as_str().unwrap_or_default();
                    if !allowed.contains(&name) {
                        return Err(format!("{filter} has no allowed option {name:?}"));
                    }
                    let value = option["value"].as_str().unwrap_or_default();
                    if !plain_value(value) {
                        return Err(format!("the value of {filter}'s {name} is not allowed"));
                    }
                    Ok((name.to_owned(), value.trim().to_owned()))
                })
                .collect::<Result<Vec<_>, String>>()?;
            Ok(Step {
                filter: filter.to_owned(),
                options,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let purpose: String = answer["purpose"]
        .as_str()
        .unwrap_or_default()
        .chars()
        .take(MAX_PURPOSE)
        .collect();
    Ok(Some(Custom { steps, purpose }))
}

/// Escapes a value for an option inside a filter graph: quoted for the option parser, then
/// with the graph parser's special characters escaped. Values never hold quotes or backslashes.
fn escaped(value: &str) -> String {
    format!("'{value}'")
        .chars()
        .flat_map(|c| {
            let escape = "\\',;[]".contains(c);
            escape.then_some('\\').into_iter().chain(std::iter::once(c))
        })
        .collect()
}

/// The chain as filter graph text, followed by Arrumo's own normalisation to `width` by `height`
/// square pixels at 30 frames a second.
pub(crate) fn chain(custom: &Custom, (width, height): (u32, u32)) -> String {
    let mut chain: Vec<String> = custom
        .steps
        .iter()
        .map(|step| {
            if step.options.is_empty() {
                step.filter.clone()
            } else {
                let options: Vec<String> = step
                    .options
                    .iter()
                    .map(|(name, value)| format!("{name}={}", escaped(value)))
                    .collect();
                format!("{}={}", step.filter, options.join(":"))
            }
        })
        .collect();
    chain.push(format!("scale={width}:{height},setsar=1,fps=30"));
    chain.join(",")
}

/// Runs the chain over a few frames: of `source` from `at` seconds when given, else of a test
/// picture. Fails when FFmpeg refuses it or it takes too long.
pub(crate) fn trial(
    custom: &Custom,
    (width, height): (u32, u32),
    source: Option<(&Path, f64)>,
) -> Result<(), String> {
    let mut command = crate::quiet_command(crate::media_tools::ffmpeg());
    command.args(["-nostdin", "-v", "error", "-protocol_whitelist", "file"]);
    match source {
        Some((path, at)) => {
            command.args(["-ss", &format!("{at:.3}"), "-i"]).arg(path);
        }
        None => {
            command
                .args(["-f", "lavfi", "-i"])
                .arg(format!("testsrc2=s={width}x{height}:r=30"));
        }
    }
    command
        .args(["-an", "-vf"])
        .arg(format!(
            "scale={width}:{height},format=yuv420p,{}",
            chain(custom, (width, height))
        ))
        .args(["-frames:v", &TRIAL_FRAMES.to_string(), "-f", "null", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|error| format!("FFmpeg could not be started ({error})"))?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(_)) => {
                let mut errors = String::new();
                if let Some(mut stderr) = child.stderr.take() {
                    let _ = std::io::Read::read_to_string(&mut stderr, &mut errors);
                }
                let first = errors.lines().find(|line| !line.trim().is_empty());
                return Err(format!(
                    "FFmpeg refused it ({})",
                    first
                        .unwrap_or("no reason given")
                        .chars()
                        .take(160)
                        .collect::<String>()
                ));
            }
            Ok(None) if started.elapsed() > TRIAL_TIME => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("it took too long on a few frames".to_owned());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(_) => return Err("FFmpeg stopped unexpectedly".to_owned()),
        }
    }
}

/// Each of the edit's cuts' custom effect, in the edit's order.
pub(crate) fn read(edit: &Value) -> Vec<Option<Custom>> {
    edit["cuts"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|cut| {
            cut.get("custom_effect")
                .and_then(|custom| serde_json::from_value(custom.clone()).ok())
        })
        .collect()
}

/// Records each kept cut's custom effect from the agent's answer, tried on a test picture of
/// `frame` size. `origins` gives the agent's cut number for each of the edit's cuts. Returns a
/// sentence for each effect left out.
pub(crate) fn place(
    edit: &mut Value,
    answer: &Value,
    origins: &[usize],
    frame: (u32, u32),
) -> Vec<String> {
    let mut problems = Vec::new();
    let Some(cuts) = edit["cuts"].as_array_mut() else {
        return problems;
    };
    for (index, cut) in cuts.iter_mut().enumerate() {
        let Some(&origin) = origins.get(index) else {
            continue;
        };
        let given = &answer["cuts"][origin]["customEffect"];
        let kept = from_answer(given).and_then(|custom| match custom {
            Some(custom) => trial(&custom, frame, None).map(|()| Some(custom)),
            None => Ok(None),
        });
        match kept {
            Ok(Some(custom)) => cut["custom_effect"] = json!(custom),
            Ok(None) => {}
            Err(reason) => problems.push(format!(
                "I left out the custom effect on cut {} because {reason}.",
                index + 1
            )),
        }
    }
    problems
}

/// A cut's custom effect as the agent writes it, to show it an earlier edit.
pub(crate) fn for_agent(custom: &Custom) -> Value {
    json!({
        "purpose": custom.purpose,
        "filters": custom.steps.iter().map(|step| json!({
            "filter": step.filter,
            "options": step.options.iter()
                .map(|(name, value)| json!({"name": name, "value": value}))
                .collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
    })
}

/// The edit's cuts as the agent is shown them again, with custom effects as it writes them.
pub(crate) fn add_for_agent(cuts: &mut Value) {
    for cut in cuts.as_array_mut().into_iter().flatten() {
        if let Some(custom) = cut
            .get("custom_effect")
            .and_then(|custom| serde_json::from_value::<Custom>(custom.clone()).ok())
        {
            cut["customEffect"] = for_agent(&custom);
            if let Some(cut) = cut.as_object_mut() {
                cut.remove("custom_effect");
            }
        }
    }
}

/// Lets the agent give each cut a custom effect.
pub(crate) fn with_schema(mut schema: Value) -> Value {
    let filters: Vec<&str> = ALLOWED.iter().map(|(name, _)| *name).collect();
    let custom = json!({
        "type": ["object", "null"],
        "additionalProperties": false,
        "required": ["purpose", "filters"],
        "properties": {
            "purpose": {"type": "string", "maxLength": MAX_PURPOSE},
            "filters": {"type": "array", "minItems": 1, "maxItems": MAX_STEPS, "items": {
                "type": "object", "additionalProperties": false,
                "required": ["filter", "options"],
                "properties": {
                    "filter": {"enum": filters},
                    "options": {"type": "array", "maxItems": MAX_OPTIONS, "items": {
                        "type": "object", "additionalProperties": false,
                        "required": ["name", "value"],
                        "properties": {
                            "name": {"type": "string", "pattern": "^[A-Za-z0-9_]{1,24}$"},
                            "value": {"type": "string", "maxLength": MAX_VALUE,
                                      "pattern": "^[A-Za-z0-9 _.+*/(),^#@-]+$"},
                        },
                    }},
                },
            }},
        },
    });
    let cut = &mut schema["properties"]["cuts"]["items"];
    if cut.is_object() {
        cut["properties"]["customEffect"] = custom;
        if let Some(required) = cut["required"].as_array_mut() {
            required.push(json!("customEffect"));
        }
    }
    schema
}

/// What the agent is told about custom effects.
pub(crate) const GUIDE: &str = "\n\nWhen no built-in effect gives a look the creator asks for, a \
    cut may carry a customEffect: up to six FFmpeg video filters applied in order to the framed \
    picture, each with its options by name and value, such as {\"filter\": \"hue\", \"options\": \
    [{\"name\": \"s\", \"value\": \"0\"}]}. Only picture filters that change each frame on its own \
    are offered; values are numbers, names, colours or FFmpeg expressions (time is t or T \
    depending on the filter, X and Y the pixel, W and H the frame; compare with gt(), lt() and \
    if()), without quotes, colons, semicolons or brackets. \
    Arrumo tries the chain first and leaves it out, saying why, when FFmpeg refuses it. Say in \
    purpose what it is for. Leave customEffect null on every cut that needs none.";

#[cfg(test)]
mod tests {
    use super::*;

    fn one(filter: &str, options: &[(&str, &str)]) -> Value {
        json!({"purpose": "test", "filters": [{"filter": filter, "options": options.iter()
            .map(|(name, value)| json!({"name": name, "value": value})).collect::<Vec<_>>()}]})
    }

    fn ffmpeg_runs() -> bool {
        crate::quiet_command(crate::media_tools::ffmpeg())
            .arg("-version")
            .output()
            .is_ok_and(|output| output.status.success())
    }

    #[test]
    fn filters_that_reach_files_commands_or_other_inputs_are_refused() {
        for filter in [
            "movie",
            "amovie",
            "subtitles",
            "ass",
            "drawtext",
            "lut3d",
            "lut1d",
            "haldclut",
            "sendcmd",
            "zmq",
            "metadata",
            "overlay",
            "split",
            "concat",
            "nullsrc",
            "testsrc",
            "color",
            "showinfo",
            "dnn_processing",
            "frei0r",
            "ocr",
            "",
            "hue;movie",
        ] {
            assert!(from_answer(&one(filter, &[])).is_err(), "{filter}");
        }
    }

    #[test]
    fn options_that_read_or_write_files_are_refused() {
        for (filter, option) in [
            ("curves", "psfile"),
            ("curves", "plot"),
            ("selectivecolor", "psfile"),
            ("drawbox", "box_source"),
            ("hue", "filename"),
            ("hue", "enable"),
            ("hue", "s:filename"),
        ] {
            assert!(
                from_answer(&one(filter, &[(option, "1")])).is_err(),
                "{filter} {option}"
            );
        }
    }

    #[test]
    fn values_that_could_end_an_option_or_a_filter_are_refused() {
        for value in [
            "1:filename=x",
            "1'",
            "1\\",
            "1;movie=x",
            "[in]",
            "1]",
            "%{pts}",
            "1\n",
            "",
            "   ",
            "1=2",
            "a|b",
            "1<2",
        ] {
            assert!(
                from_answer(&one("hue", &[("s", value)])).is_err(),
                "{value:?}"
            );
        }
        let long = "1".repeat(MAX_VALUE + 1);
        assert!(from_answer(&one("hue", &[("s", &long)])).is_err());
        let many = json!({"purpose": "", "filters": vec![json!({"filter": "negate", "options": []}); MAX_STEPS + 1]});
        assert!(from_answer(&many).is_err());
        assert_eq!(from_answer(&Value::Null), Ok(None));
        assert_eq!(
            from_answer(&json!({"purpose": "", "filters": []})),
            Ok(None)
        );
    }

    #[test]
    fn values_are_quoted_and_escaped_so_commas_stay_inside_them() {
        let custom = from_answer(&one("geq", &[("lum", "if(gt(X,W/2),255,lum(X,Y))")]))
            .unwrap()
            .unwrap();
        assert_eq!(
            chain(&custom, (64, 36)),
            "geq=lum=\\'if(gt(X\\,W/2)\\,255\\,lum(X\\,Y))\\',scale=64:36,setsar=1,fps=30"
        );
        let shown = for_agent(&custom);
        assert_eq!(from_answer(&shown).unwrap().unwrap(), custom);
    }

    #[test]
    fn a_comma_in_a_value_cannot_add_a_filter() {
        if !ffmpeg_runs() {
            eprintln!("FFmpeg is unavailable; skipping the custom filter trial");
            return;
        }
        // Read as one value, `0,vflip` is not a number, so FFmpeg refuses the chain instead of
        // running a second filter.
        let custom = from_answer(&one("hue", &[("s", "0,vflip")]))
            .unwrap()
            .unwrap();
        assert!(trial(&custom, (64, 36), None).is_err());
        let fine = from_answer(&one("hue", &[("s", "0")])).unwrap().unwrap();
        assert_eq!(trial(&fine, (64, 36), None), Ok(()));
    }

    #[test]
    fn every_allowed_filter_and_option_exists_and_runs() {
        if !ffmpeg_runs() {
            eprintln!("FFmpeg is unavailable; skipping the custom filter conformance check");
            return;
        }
        for (filter, options) in ALLOWED {
            let help = crate::quiet_command(crate::media_tools::ffmpeg())
                .args(["-hide_banner", "-h", &format!("filter={filter}")])
                .output()
                .unwrap();
            let help = String::from_utf8_lossy(&help.stdout);
            assert!(
                help.contains(&format!("Filter {filter}")),
                "{filter} is missing"
            );
            for option in *options {
                assert!(
                    help.lines()
                        .any(|line| line.split_whitespace().next() == Some(option)),
                    "{filter} has no option {option}"
                );
            }
            // geq has no default expression.
            let needed = if *filter == "geq" {
                vec![("lum".to_owned(), "lum(X,Y)".to_owned())]
            } else {
                Vec::new()
            };
            let custom = Custom {
                steps: vec![Step {
                    filter: (*filter).to_owned(),
                    options: needed,
                }],
                purpose: String::new(),
            };
            for frame in [(64, 36), (65, 37)] {
                assert_eq!(trial(&custom, frame, None), Ok(()), "{filter} at {frame:?}");
            }
        }
    }

    #[test]
    fn placing_keeps_working_chains_and_says_why_others_are_left_out() {
        if !ffmpeg_runs() {
            return;
        }
        let answer = json!({"cuts": [
            {"customEffect": one("hue", &[("s", "0")])},
            {"customEffect": one("movie", &[])},
            {"customEffect": one("hue", &[("s", "nonsense")])},
            {"customEffect": null},
        ]});
        let mut edit = json!({"cuts": [{}, {}, {}, {}]});
        let problems = place(&mut edit, &answer, &[0, 1, 2, 3], (64, 36));
        assert!(edit["cuts"][0]["custom_effect"].is_object());
        assert!(edit["cuts"][1].get("custom_effect").is_none());
        assert!(edit["cuts"][2].get("custom_effect").is_none());
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(
            problems[0].contains("cut 2") && problems[0].contains("movie"),
            "{problems:?}"
        );
        assert!(problems[1].contains("FFmpeg refused"), "{problems:?}");
        assert_eq!(
            read(&edit).iter().filter(|custom| custom.is_some()).count(),
            1
        );
    }
}
