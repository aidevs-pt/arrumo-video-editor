//! How much new media one asset plan or preview revision usually orders from the creator's
//! providers. Each order costs provider credits, so above these amounts Arrumo asks first, unless
//! the creator chose to make everything or to order nothing.

use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};

use crate::WorkspaceStore;

pub const DEFAULT_MAX_MEDIA: u32 = 12;
pub const DEFAULT_MAX_CLIPS: u32 = 6;

/// What happens when a plan or revision orders more than the usual amounts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaOrderMode {
    /// Nothing is ordered until the creator answers.
    #[default]
    Ask,
    /// Everything the agent orders is made.
    MakeAll,
    /// The agent orders no new media.
    None,
}

impl MediaOrderMode {
    fn stored(self) -> Option<&'static str> {
        match self {
            Self::Ask => None,
            Self::MakeAll => Some("make_all"),
            Self::None => Some("none"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct MediaOrderLimits {
    /// New pieces of media of any kind one plan or revision usually orders.
    pub max_media: u32,
    /// How many of them are usually video clips, which cost the most.
    pub max_clips: u32,
    pub mode: MediaOrderMode,
    pub default_max_media: u32,
    pub default_max_clips: u32,
}

impl WorkspaceStore {
    pub fn media_order_limits(&self) -> rusqlite::Result<MediaOrderLimits> {
        let (media, clips, mode): (Option<u32>, Option<u32>, Option<String>) = self
            .0
            .query_row(
                "SELECT max_media, max_clips, mode FROM media_order_limits WHERE id = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?
            .unwrap_or_default();
        let mode = match mode.as_deref() {
            Some("make_all") => MediaOrderMode::MakeAll,
            Some("none") => MediaOrderMode::None,
            _ => MediaOrderMode::Ask,
        };
        let max_media = media.unwrap_or(DEFAULT_MAX_MEDIA);
        Ok(MediaOrderLimits {
            max_media,
            // Clips are some of the media, so never more than it.
            max_clips: clips.unwrap_or(DEFAULT_MAX_CLIPS).min(max_media),
            mode,
            default_max_media: DEFAULT_MAX_MEDIA,
            default_max_clips: DEFAULT_MAX_CLIPS,
        })
    }

    /// Sets both limits; `None` restores a default. Clips may not exceed the media limit.
    pub fn set_media_order_limits(
        &self,
        max_media: Option<u32>,
        max_clips: Option<u32>,
    ) -> rusqlite::Result<MediaOrderLimits> {
        let media = max_media.unwrap_or(DEFAULT_MAX_MEDIA);
        if max_clips.is_some_and(|clips| clips > media) {
            return Err(rusqlite::Error::InvalidQuery);
        }
        self.0.execute(
            "INSERT INTO media_order_limits (id, max_media, max_clips) VALUES (1, ?1, ?2)
             ON CONFLICT(id) DO UPDATE SET max_media = excluded.max_media, max_clips = excluded.max_clips",
            rusqlite::params![max_media, max_clips],
        )?;
        self.media_order_limits()
    }

    /// Chooses what happens above the usual amounts.
    pub fn set_media_order_mode(&self, mode: MediaOrderMode) -> rusqlite::Result<MediaOrderLimits> {
        self.0.execute(
            "INSERT INTO media_order_limits (id, mode) VALUES (1, ?1)
             ON CONFLICT(id) DO UPDATE SET mode = excluded.mode",
            [mode.stored()],
        )?;
        self.media_order_limits()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_default_to_twelve_and_six_and_can_be_raised() {
        let store = WorkspaceStore::open(":memory:").unwrap();
        let limits = store.media_order_limits().unwrap();
        assert_eq!((limits.max_media, limits.max_clips), (12, 6));
        let raised = store.set_media_order_limits(Some(30), Some(20)).unwrap();
        assert_eq!((raised.max_media, raised.max_clips), (30, 20));
        let many = store.set_media_order_limits(Some(400), Some(120)).unwrap();
        assert_eq!((many.max_media, many.max_clips), (400, 120));
        assert!(
            store.set_media_order_limits(Some(4), Some(5)).is_err(),
            "clips are part of the media"
        );
        let zero = store.set_media_order_limits(Some(0), Some(0)).unwrap();
        assert_eq!(
            (zero.max_media, zero.max_clips),
            (0, 0),
            "ask before ordering anything"
        );
        // A lower media limit with the default clips keeps clips within it.
        let low = store.set_media_order_limits(Some(2), None).unwrap();
        assert_eq!((low.max_media, low.max_clips), (2, 2));
        let reset = store.set_media_order_limits(None, None).unwrap();
        assert_eq!((reset.max_media, reset.max_clips), (12, 6));
        assert_eq!(reset.mode, MediaOrderMode::Ask);
        let never = store.set_media_order_mode(MediaOrderMode::MakeAll).unwrap();
        assert_eq!((never.mode, never.max_media), (MediaOrderMode::MakeAll, 12));
        let raised = store.set_media_order_limits(Some(20), None).unwrap();
        assert_eq!(
            raised.mode,
            MediaOrderMode::MakeAll,
            "the amounts keep the mode"
        );
        let none = store.set_media_order_mode(MediaOrderMode::None).unwrap();
        assert_eq!(none.mode, MediaOrderMode::None);
        let ask = store.set_media_order_mode(MediaOrderMode::Ask).unwrap();
        assert_eq!((ask.mode, ask.max_media), (MediaOrderMode::Ask, 20));
    }

    #[test]
    fn a_stored_zero_becomes_ordering_nothing() {
        let connection = rusqlite::Connection::open_in_memory().unwrap();
        connection
            .execute_batch(include_str!("../migrations/070-media-order-limits.sql"))
            .unwrap();
        connection
            .execute("INSERT INTO media_order_limits VALUES (1, 0, 0)", [])
            .unwrap();
        for migration in [
            include_str!("../migrations/079-media-order-limits-no-ceiling.sql"),
            "CREATE TABLE generation_runs (id INTEGER PRIMARY KEY);",
            include_str!("../migrations/080-media-requests.sql"),
        ] {
            connection.execute_batch(migration).unwrap();
        }
        let row: (Option<i64>, Option<i64>, Option<String>) = connection
            .query_row(
                "SELECT max_media, max_clips, mode FROM media_order_limits",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(row, (None, None, Some("none".into())));
    }

    #[test]
    fn limits_set_under_the_old_ceiling_are_kept_and_can_go_past_it() {
        let connection = rusqlite::Connection::open_in_memory().unwrap();
        connection
            .execute_batch(include_str!("../migrations/070-media-order-limits.sql"))
            .unwrap();
        connection
            .execute("INSERT INTO media_order_limits VALUES (1, 50, 50)", [])
            .unwrap();
        assert!(
            connection
                .execute("UPDATE media_order_limits SET max_media = 51", [])
                .is_err()
        );
        connection
            .execute_batch(include_str!(
                "../migrations/079-media-order-limits-no-ceiling.sql"
            ))
            .unwrap();
        let read = |connection: &rusqlite::Connection| {
            connection
                .query_row(
                    "SELECT max_media, max_clips FROM media_order_limits WHERE id = 1",
                    [],
                    |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
                )
                .unwrap()
        };
        assert_eq!(read(&connection), (50, 50));
        connection
            .execute(
                "UPDATE media_order_limits SET max_media = 400, max_clips = 90",
                [],
            )
            .unwrap();
        assert_eq!(read(&connection), (400, 90));
        assert!(
            connection
                .execute("UPDATE media_order_limits SET max_media = -1", [])
                .is_err()
        );
    }
}
