//! Where text and key visuals stay visible once a platform draws its own buttons, account name and
//! caption over a video. Areas are fractions of the frame, measured from each edge.
//!
//! Figures for 1080 × 1920 vertical feeds, checked 2026-12-04. Meta's Reels figures are published
//! (14 % top, 35 % bottom, 6 % at the sides). TikTok and YouTube publish none in a usable form,
//! so theirs are reported figures from creator templates.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The margin every format keeps, the one animations have always been checked against.
pub(crate) const GENERAL_MARGIN: f64 = 0.06;

/// From this height-to-width ratio a format counts as a full-screen vertical video (9:16 is 1.78).
const VERTICAL_RATIO: f64 = 1.7;

/// Room to keep clear inside each edge, as fractions of the frame.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Insets {
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
    pub left: f64,
}

/// A block of buttons standing in from the right edge, from `from_y` down to the bottom inset.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ButtonColumn {
    pub from_x: f64,
    pub from_y: f64,
}

struct PlatformArea {
    name: &'static str,
    insets: Insets,
    buttons: Option<ButtonColumn>,
}

const fn sides(top: f64, right: f64, bottom: f64, left: f64) -> Insets {
    Insets {
        top,
        right,
        bottom,
        left,
    }
}

const TIKTOK: PlatformArea = PlatformArea {
    name: "TikTok",
    insets: sides(0.125, 0.1111, 0.3438, 0.1111),
    buttons: Some(ButtonColumn {
        from_x: 0.7222,
        from_y: 0.4375,
    }),
};
const YOUTUBE_SHORTS: PlatformArea = PlatformArea {
    name: "YouTube Shorts",
    insets: sides(0.15, 0.1778, 0.35, 0.0444),
    buttons: None,
};
const INSTAGRAM_REELS: PlatformArea = PlatformArea {
    name: "Instagram Reels",
    insets: sides(0.14, 0.06, 0.35, 0.06),
    buttons: None,
};
const INSTAGRAM_STORIES: PlatformArea = PlatformArea {
    name: "Instagram Stories",
    insets: sides(0.14, 0.06, 0.35, 0.06),
    buttons: None,
};
const FACEBOOK_REELS: PlatformArea = PlatformArea {
    name: "Facebook Reels",
    insets: sides(0.14, 0.06, 0.35, 0.06),
    buttons: None,
};
const VERTICAL_FEEDS: [&PlatformArea; 5] = [
    &TIKTOK,
    &YOUTUBE_SHORTS,
    &INSTAGRAM_REELS,
    &INSTAGRAM_STORIES,
    &FACEBOOK_REELS,
];

/// The vertical feed a platform the creator named posts to, if Arrumo knows its area. A vertical
/// video for YouTube, Instagram or Facebook is a Short or a Reel.
fn vertical_feed(platform: &str) -> Option<&'static PlatformArea> {
    let name = platform.to_lowercase();
    let has = |word: &str| name.contains(word);
    if has("tiktok") || has("tik tok") {
        Some(&TIKTOK)
    } else if has("youtube") || has("short") {
        Some(&YOUTUBE_SHORTS)
    } else if has("facebook") {
        Some(&FACEBOOK_REELS)
    } else if has("stor") && has("instagram") {
        Some(&INSTAGRAM_STORIES)
    } else if has("instagram") || has("reel") {
        Some(&INSTAGRAM_REELS)
    } else {
        None
    }
}

/// Room set by hand on an output format, in percent of the frame from each edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SafeAreaPercent {
    pub top: u8,
    pub right: u8,
    pub bottom: u8,
    pub left: u8,
}

impl SafeAreaPercent {
    /// Each edge up to 45 %, leaving at least a tenth of the frame both ways.
    pub(crate) fn valid(&self) -> bool {
        [self.top, self.right, self.bottom, self.left]
            .iter()
            .all(|edge| *edge <= 45)
            && u16::from(self.top) + u16::from(self.bottom) <= 90
            && u16::from(self.left) + u16::from(self.right) <= 90
    }
}

/// What a format's safe area was taken from.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SafeAreaBasis {
    /// Set by hand on the output format.
    Format,
    /// The named platforms' feeds, the strictest edge of each.
    Platforms { names: Vec<String> },
    /// A vertical format with no platform Arrumo knows: every vertical feed at once.
    EveryVerticalFeed,
    /// Not a vertical feed format: the general margin.
    General,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SafeArea {
    pub insets: Insets,
    /// Buttons that also cover part of the right side above the bottom inset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub button_column: Option<ButtonColumn>,
    pub basis: SafeAreaBasis,
}

impl SafeArea {
    fn general() -> Self {
        Self {
            insets: sides(
                GENERAL_MARGIN,
                GENERAL_MARGIN,
                GENERAL_MARGIN,
                GENERAL_MARGIN,
            ),
            button_column: None,
            basis: SafeAreaBasis::General,
        }
    }

    /// The area for a format of `width` × `height` posted to `platform`, the comma-separated
    /// platforms the creator named. A hand-set area wins.
    pub fn resolve(
        width: u32,
        height: u32,
        platform: Option<&str>,
        by_hand: Option<SafeAreaPercent>,
    ) -> Self {
        if let Some(set) = by_hand {
            let share = |edge: u8| f64::from(edge) / 100.0;
            return Self {
                insets: sides(
                    share(set.top),
                    share(set.right),
                    share(set.bottom),
                    share(set.left),
                ),
                button_column: None,
                basis: SafeAreaBasis::Format,
            };
        }
        if f64::from(height) < f64::from(width.max(1)) * VERTICAL_RATIO {
            return Self::general();
        }
        let mut feeds: Vec<&PlatformArea> = Vec::new();
        for feed in platform
            .unwrap_or_default()
            .split(',')
            .filter_map(vertical_feed)
        {
            if !feeds.iter().any(|known| known.name == feed.name) {
                feeds.push(feed);
            }
        }
        let basis = if feeds.is_empty() {
            feeds.extend(VERTICAL_FEEDS);
            SafeAreaBasis::EveryVerticalFeed
        } else {
            SafeAreaBasis::Platforms {
                names: feeds.iter().map(|feed| feed.name.to_owned()).collect(),
            }
        };
        let mut area = Self::general();
        area.basis = basis;
        for feed in feeds {
            let insets = &mut area.insets;
            insets.top = insets.top.max(feed.insets.top);
            insets.right = insets.right.max(feed.insets.right);
            insets.bottom = insets.bottom.max(feed.insets.bottom);
            insets.left = insets.left.max(feed.insets.left);
            if let Some(buttons) = feed.buttons {
                area.button_column = Some(match area.button_column {
                    Some(known) => ButtonColumn {
                        from_x: known.from_x.min(buttons.from_x),
                        from_y: known.from_y.min(buttons.from_y),
                    },
                    None => buttons,
                });
            }
        }
        // A column already inside the right inset covers nothing more.
        if area
            .button_column
            .is_some_and(|column| column.from_x >= 1.0 - area.insets.right)
        {
            area.button_column = None;
        }
        area
    }

    /// The area frozen into a run's format entry when it was queued, or for a run queued before
    /// safe areas, the one its platform and format give now.
    pub(crate) fn of_entry(entry: &Value, platform: Option<&str>) -> Self {
        if let Ok(area) = serde_json::from_value::<FrozenArea>(entry["safe_area"].clone()) {
            return area.into();
        }
        let format = &entry["format"];
        let size = |key: &str| format[key].as_u64().unwrap_or(0) as u32;
        let by_hand =
            serde_json::from_value(entry["delivery"]["supplemental"]["safe_area"].clone()).ok();
        Self::resolve(size("width"), size("height"), platform, by_hand)
    }

    /// How the area reads in an agent's brief.
    pub(crate) fn brief(&self) -> Value {
        json!(self)
    }

    /// The ffmpeg filters that draw this area on a frame: the inner edge, and the button column
    /// when there is one.
    pub(crate) fn drawbox_filter(&self, color: &str) -> String {
        let Insets {
            top,
            right,
            bottom,
            left,
        } = self.insets;
        let mut filter = format!(
            "drawbox=x=iw*{left:.4}:y=ih*{top:.4}:w=iw*{:.4}:h=ih*{:.4}:c={color}:t=2",
            1.0 - left - right,
            1.0 - top - bottom,
        );
        if let Some(column) = self.button_column {
            let width = (1.0 - right - column.from_x).max(0.0);
            let height = (1.0 - bottom - column.from_y).max(0.0);
            filter.push_str(&format!(
                ",drawbox=x=iw*{:.4}:y=ih*{:.4}:w=iw*{width:.4}:h=ih*{height:.4}:c={color}:t=2",
                column.from_x, column.from_y,
            ));
        }
        filter
    }
}

/// The serialized form read back from a snapshot.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FrozenArea {
    insets: FrozenInsets,
    button_column: Option<FrozenColumn>,
    basis: Value,
}

#[derive(Deserialize)]
struct FrozenInsets {
    top: f64,
    right: f64,
    bottom: f64,
    left: f64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FrozenColumn {
    from_x: f64,
    from_y: f64,
}

impl From<FrozenArea> for SafeArea {
    fn from(area: FrozenArea) -> Self {
        let basis = match area.basis["kind"].as_str() {
            Some("format") => SafeAreaBasis::Format,
            Some("platforms") => SafeAreaBasis::Platforms {
                names: serde_json::from_value(area.basis["names"].clone()).unwrap_or_default(),
            },
            Some("every_vertical_feed") => SafeAreaBasis::EveryVerticalFeed,
            _ => SafeAreaBasis::General,
        };
        Self {
            insets: sides(
                area.insets.top,
                area.insets.right,
                area.insets.bottom,
                area.insets.left,
            ),
            button_column: area.button_column.map(|column| ButtonColumn {
                from_x: column.from_x,
                from_y: column.from_y,
            }),
            basis,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn landscape_and_square_formats_keep_the_general_margin() {
        for (width, height) in [(1920, 1080), (1080, 1080), (1080, 1350)] {
            let area = SafeArea::resolve(width, height, Some("TikTok"), None);
            assert_eq!(area, SafeArea::general(), "{width}x{height}");
        }
    }

    #[test]
    fn a_named_platform_gives_its_own_area() {
        let reels = SafeArea::resolve(1080, 1920, Some("instagram reels"), None);
        assert_eq!(reels.insets, sides(0.14, 0.06, 0.35, 0.06));
        assert_eq!(
            reels.basis,
            SafeAreaBasis::Platforms {
                names: vec!["Instagram Reels".into()]
            }
        );
        let shorts = SafeArea::resolve(1080, 1920, Some("YouTube"), None);
        // YouTube's narrow left inset never goes below the general margin.
        assert_eq!(shorts.insets, sides(0.15, 0.1778, 0.35, 0.06));
        let tiktok = SafeArea::resolve(720, 1280, Some(" TIKTOK "), None);
        assert_eq!(
            tiktok.button_column.map(|column| column.from_x),
            Some(0.7222)
        );
    }

    #[test]
    fn several_platforms_keep_the_strictest_edge_of_each() {
        let area = SafeArea::resolve(1080, 1920, Some("TikTok, YouTube Shorts, LinkedIn"), None);
        assert_eq!(area.insets, sides(0.15, 0.1778, 0.35, 0.1111));
        assert_eq!(
            area.button_column,
            Some(ButtonColumn {
                from_x: 0.7222,
                from_y: 0.4375
            })
        );
        assert_eq!(
            area.basis,
            SafeAreaBasis::Platforms {
                names: vec!["TikTok".into(), "YouTube Shorts".into()]
            }
        );
    }

    #[test]
    fn a_vertical_format_without_a_known_feed_keeps_clear_of_all_of_them() {
        for platform in [None, Some(""), Some("X, LinkedIn")] {
            let area = SafeArea::resolve(1080, 1920, platform, None);
            assert_eq!(area.basis, SafeAreaBasis::EveryVerticalFeed);
            assert_eq!(area.insets, sides(0.15, 0.1778, 0.35, 0.1111));
            assert!(area.button_column.is_some());
        }
    }

    #[test]
    fn an_area_set_by_hand_wins_and_is_checked() {
        let set = SafeAreaPercent {
            top: 10,
            right: 20,
            bottom: 30,
            left: 5,
        };
        let area = SafeArea::resolve(1920, 1080, Some("TikTok"), Some(set));
        assert_eq!(area.insets, sides(0.1, 0.2, 0.3, 0.05));
        assert_eq!(area.basis, SafeAreaBasis::Format);
        assert!(set.valid());
        assert!(!SafeAreaPercent { top: 46, ..set }.valid());
        assert!(
            !SafeAreaPercent {
                top: 45,
                bottom: 46,
                ..set
            }
            .valid()
        );
    }

    #[test]
    fn a_frozen_area_reads_back_and_older_runs_resolve_one() {
        let area = SafeArea::resolve(1080, 1920, Some("TikTok"), None);
        let entry = json!({"format": {"width": 1920, "height": 1080}, "safe_area": area.brief()});
        assert_eq!(SafeArea::of_entry(&entry, None), area);
        let older = json!({"format": {"width": 1080, "height": 1920},
            "delivery": {"supplemental": {}}});
        assert_eq!(
            SafeArea::of_entry(&older, Some("YouTube Shorts")).insets,
            sides(0.15, 0.1778, 0.35, 0.06)
        );
    }

    #[test]
    fn the_drawn_guide_includes_the_button_column() {
        let filter = SafeArea::resolve(1080, 1920, Some("TikTok"), None).drawbox_filter("yellow");
        assert_eq!(filter.matches("drawbox").count(), 2);
        assert_eq!(
            SafeArea::general()
                .drawbox_filter("yellow")
                .matches("drawbox")
                .count(),
            1
        );
    }
}
