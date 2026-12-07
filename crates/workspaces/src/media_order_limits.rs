//! How much new media one asset plan or preview revision may order from the creator's
//! providers. Each order costs provider credits, so the app keeps a limit the creator sets, with
//! no ceiling on it.

use rusqlite::OptionalExtension;
use serde::Serialize;

use crate::WorkspaceStore;

pub const DEFAULT_MAX_MEDIA: u32 = 12;
pub const DEFAULT_MAX_CLIPS: u32 = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct MediaOrderLimits {
    /// New pieces of media of any kind one plan or revision may order.
    pub max_media: u32,
    /// How many of them may be video clips, which cost the most.
    pub max_clips: u32,
    pub default_max_media: u32,
    pub default_max_clips: u32,
}

impl WorkspaceStore {
    pub fn media_order_limits(&self) -> rusqlite::Result<MediaOrderLimits> {
        let (media, clips): (Option<u32>, Option<u32>) = self
            .0
            .query_row(
                "SELECT max_media, max_clips FROM media_order_limits WHERE id = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .unwrap_or_default();
        let max_media = media.unwrap_or(DEFAULT_MAX_MEDIA);
        Ok(MediaOrderLimits {
            max_media,
            // Clips are some of the media, so never more than it.
            max_clips: clips.unwrap_or(DEFAULT_MAX_CLIPS).min(max_media),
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
        let none = store.set_media_order_limits(Some(0), Some(0)).unwrap();
        assert_eq!((none.max_media, none.max_clips), (0, 0));
        // A lower media limit with the default clips keeps clips within it.
        let low = store.set_media_order_limits(Some(2), None).unwrap();
        assert_eq!((low.max_media, low.max_clips), (2, 2));
        let reset = store.set_media_order_limits(None, None).unwrap();
        assert_eq!((reset.max_media, reset.max_clips), (12, 6));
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
