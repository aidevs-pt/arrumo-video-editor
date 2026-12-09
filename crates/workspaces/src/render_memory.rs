//! How much memory renders may use on this computer. The level sets how many layers FFmpeg draws
//! in one run, how many threads decode clip layers and encode video, how many scenes are joined
//! at once, and how many scenes, cuts and inserts render side by side. It changes how long a render takes and how much memory it needs, not what it
//! makes, so it is not part of a run's snapshot. A render that runs out of memory fails with
//! [`OutOfMemory`], and the app asks the creator to choose a lower level.

use std::{
    error::Error,
    sync::atomic::{AtomicU8, Ordering},
};

use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};

use crate::WorkspaceStore;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RenderMemory {
    Light,
    Balanced,
    Fast,
    Maximum,
}

/// What one level allows a render.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RenderBudget {
    /// Units one FFmpeg run may open (see `motion_spec::layer_units`).
    pub run_units: usize,
    /// Threads that decode each clip layer and earlier run; 0 lets FFmpeg choose.
    pub decode_threads: u8,
    /// Threads that encode the video.
    pub encode_threads: u8,
    /// Scenes joined through their transitions in one run.
    pub join_batch: usize,
    /// Scenes, cuts and inserts rendered at the same time.
    pub parallel: usize,
}

impl RenderMemory {
    const ALL: [Self; 4] = [Self::Light, Self::Balanced, Self::Fast, Self::Maximum];

    pub(crate) const fn budget(self) -> RenderBudget {
        match self {
            Self::Light => RenderBudget {
                run_units: 12,
                decode_threads: 1,
                encode_threads: 1,
                join_batch: 6,
                parallel: 1,
            },
            Self::Balanced => RenderBudget {
                run_units: 24,
                decode_threads: 1,
                encode_threads: 2,
                join_batch: 12,
                parallel: 1,
            },
            Self::Fast => RenderBudget {
                run_units: 48,
                decode_threads: 0,
                encode_threads: 4,
                join_batch: 24,
                parallel: 1,
            },
            Self::Maximum => RenderBudget {
                run_units: 48,
                decode_threads: 0,
                encode_threads: 4,
                join_batch: 24,
                parallel: 3,
            },
        }
    }

    /// About the most one 1080p render step uses at this level. A preview with a clip in each of
    /// eight overlays peaked at 0.56, 0.73 and 1.49 GB, with room left for a step whose run is
    /// filled with clip layers. Maximum renders three such parts at once.
    const fn megabytes(self) -> u32 {
        match self {
            Self::Light => 1024,
            Self::Balanced => 1536,
            Self::Fast => 3072,
            Self::Maximum => 6144,
        }
    }

    /// The highest level whose renders use at most a fifth of the computer's memory, leaving the
    /// rest to the system, the app and the creator's other apps.
    fn recommended(total_megabytes: Option<u64>) -> Self {
        let Some(total) = total_megabytes else {
            return Self::Balanced;
        };
        Self::ALL
            .into_iter()
            .rev()
            .find(|level| u64::from(level.megabytes()) * 5 <= total)
            .unwrap_or(Self::Light)
    }

    fn name(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Balanced => "balanced",
            Self::Fast => "fast",
            Self::Maximum => "maximum",
        }
    }

    fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|level| level.name() == name)
    }
}

static LEVEL: AtomicU8 = AtomicU8::new(RenderMemory::Balanced as u8);

/// The budget for renders in this process, as last loaded by [`WorkspaceStore::use_render_memory`].
pub(crate) fn budget() -> RenderBudget {
    RenderMemory::ALL
        .get(usize::from(LEVEL.load(Ordering::Relaxed)))
        .copied()
        .unwrap_or(RenderMemory::Balanced)
        .budget()
}

#[derive(Debug, Serialize)]
pub struct LevelEstimate {
    pub level: RenderMemory,
    pub megabytes: u32,
}

#[derive(Debug, Serialize)]
pub struct RenderMemorySettings {
    pub override_level: Option<RenderMemory>,
    pub recommended: RenderMemory,
    pub effective: RenderMemory,
    pub total_megabytes: Option<u64>,
    pub levels: Vec<LevelEstimate>,
    /// When a render last ran out of memory, if it did after the level was last chosen.
    pub out_of_memory_at: Option<i64>,
}

impl WorkspaceStore {
    pub fn render_memory_settings(&self) -> rusqlite::Result<RenderMemorySettings> {
        let (chosen, out_of_memory_at): (Option<String>, Option<i64>) = self
            .0
            .query_row(
                "SELECT memory, out_of_memory_at FROM render_settings WHERE id = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .unwrap_or_default();
        let override_level = chosen.as_deref().and_then(RenderMemory::parse);
        let total_megabytes = total_memory_megabytes();
        let recommended = RenderMemory::recommended(total_megabytes);
        Ok(RenderMemorySettings {
            override_level,
            recommended,
            effective: override_level.unwrap_or(recommended),
            total_megabytes,
            levels: RenderMemory::ALL
                .into_iter()
                .map(|level| LevelEstimate {
                    level,
                    megabytes: level.megabytes(),
                })
                .collect(),
            out_of_memory_at,
        })
    }

    /// Chooses the level, or the recommended one with `None`, and clears the out-of-memory
    /// warning, since the creator has acted on it.
    pub fn set_render_memory(
        &self,
        level: Option<RenderMemory>,
    ) -> rusqlite::Result<RenderMemorySettings> {
        self.0.execute(
            "INSERT INTO render_settings (id, memory, out_of_memory_at) VALUES (1, ?1, NULL)
             ON CONFLICT(id) DO UPDATE SET memory = excluded.memory, out_of_memory_at = NULL",
            [level.map(RenderMemory::name)],
        )?;
        self.render_memory_settings()
    }

    /// Loads the chosen level for renders in this process. Called as each step starts, so a
    /// change in Settings applies to the next step.
    pub(crate) fn use_render_memory(&self) {
        if let Ok(settings) = self.render_memory_settings() {
            LEVEL.store(settings.effective as u8, Ordering::Relaxed);
        }
    }

    /// Marks the run's failure as running out of memory, for the run page and Settings.
    pub(crate) fn record_out_of_memory(&self, run_id: i64) -> rusqlite::Result<()> {
        self.0.execute(
            "UPDATE generation_activity SET kind = 'out_of_memory'
             WHERE id = (SELECT max(id) FROM generation_activity WHERE run_id = ?1)
               AND state = 'failed'",
            [run_id],
        )?;
        self.0.execute(
            "INSERT INTO render_settings (id, out_of_memory_at) VALUES (1, unixepoch())
             ON CONFLICT(id) DO UPDATE SET out_of_memory_at = excluded.out_of_memory_at",
            [],
        )?;
        Ok(())
    }
}

/// A render that ran out of memory: the system stopped FFmpeg, or FFmpeg could not allocate.
/// Its source is FFmpeg's failure, for the report.
#[derive(Debug)]
pub(crate) struct OutOfMemory(pub std::io::Error);

impl OutOfMemory {
    pub(crate) const MESSAGE: &'static str = "Rendering ran out of memory. Choose less memory for \
        rendering in Settings › Quality, or close other apps, then retry.";
}

impl std::fmt::Display for OutOfMemory {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(Self::MESSAGE)
    }
}

impl Error for OutOfMemory {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(&self.0)
    }
}

/// FFmpeg's failure, as [`OutOfMemory`] when that is why it ended.
pub(crate) fn ffmpeg_error(
    status: std::process::ExitStatus,
    headline: &str,
    errors: &str,
    args: impl IntoIterator<Item = impl AsRef<std::ffi::OsStr>>,
) -> Box<dyn Error> {
    let failure = crate::quiet_process::ffmpeg_failure(headline, errors, args);
    if ran_out_of_memory(status, errors) {
        Box::new(OutOfMemory(failure))
    } else {
        failure.into()
    }
}

/// Whether the error, or one it wraps, is [`OutOfMemory`].
pub(crate) fn is_out_of_memory(error: &(dyn Error + 'static)) -> bool {
    crate::quiet_process::error_sources(error).any(|error| {
        error.is::<OutOfMemory>()
            || error
                .downcast_ref::<std::io::Error>()
                .and_then(std::io::Error::get_ref)
                .is_some_and(|inner| inner.is::<OutOfMemory>())
    })
}

/// Whether FFmpeg ended for lack of memory: killed by the system (Linux and macOS stop the
/// largest process with SIGKILL), Windows' out-of-memory status, or FFmpeg's own report.
pub(crate) fn ran_out_of_memory(status: std::process::ExitStatus, errors: &str) -> bool {
    #[cfg(unix)]
    if std::os::unix::process::ExitStatusExt::signal(&status) == Some(libc::SIGKILL) {
        return true;
    }
    #[cfg(windows)]
    if status.code().map(|code| code as u32) == Some(0xC000_0017) {
        return true;
    }
    #[cfg(not(any(unix, windows)))]
    let _ = status;
    errors.contains("Cannot allocate memory") || errors.contains("Out of memory")
}

fn total_memory_megabytes() -> Option<u64> {
    #[cfg(unix)]
    {
        // SAFETY: sysconf reads system constants and has no preconditions.
        let (pages, size) = unsafe {
            (
                libc::sysconf(libc::_SC_PHYS_PAGES),
                libc::sysconf(libc::_SC_PAGESIZE),
            )
        };
        let bytes = u64::try_from(pages).ok()? * u64::try_from(size).ok()?;
        Some(bytes / (1024 * 1024)).filter(|megabytes| *megabytes > 0)
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut status = MEMORYSTATUSEX {
            dwLength: size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        // SAFETY: `status` is a valid MEMORYSTATUSEX with its length set, as the call requires.
        (unsafe { GlobalMemoryStatusEx(&mut status) } != 0)
            .then_some(status.ullTotalPhys / (1024 * 1024))
    }
    #[cfg(not(any(unix, windows)))]
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_recommended_level_leaves_most_memory_free() {
        assert_eq!(
            RenderMemory::recommended(Some(4 * 1024)),
            RenderMemory::Light
        );
        assert_eq!(
            RenderMemory::recommended(Some(8 * 1024)),
            RenderMemory::Balanced
        );
        assert_eq!(
            RenderMemory::recommended(Some(13 * 1024)),
            RenderMemory::Balanced
        );
        assert_eq!(
            RenderMemory::recommended(Some(16 * 1024)),
            RenderMemory::Fast
        );
        // A 32 GB computer reports a little less than 32 GiB.
        assert_eq!(
            RenderMemory::recommended(Some(31 * 1024)),
            RenderMemory::Maximum
        );
        assert_eq!(
            RenderMemory::recommended(Some(24 * 1024)),
            RenderMemory::Fast
        );
        assert_eq!(RenderMemory::recommended(None), RenderMemory::Balanced);
    }

    #[test]
    fn a_level_chosen_before_maximum_existed_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("arrumo.db");
        {
            let store = WorkspaceStore::open(&path).unwrap();
            store
                .0
                .execute_batch(&format!(
                    "DROP TABLE render_settings; DROP TABLE media_requests; DROP TABLE plugin_activity; DROP TABLE plugin_store;
                     {}
                     INSERT INTO render_settings (id, memory, out_of_memory_at) VALUES (1, 'fast', 9);",
                    include_str!("../migrations/077-render-settings.sql")
                ))
                .unwrap();
        }
        let store = WorkspaceStore::open(&path).unwrap();
        let kept = store.render_memory_settings().unwrap();
        assert_eq!(kept.override_level, Some(RenderMemory::Fast));
        assert_eq!(kept.out_of_memory_at, Some(9));
        let maximum = store
            .set_render_memory(Some(RenderMemory::Maximum))
            .unwrap();
        assert_eq!(maximum.effective, RenderMemory::Maximum);
        assert_eq!(maximum.levels.len(), 4);
    }

    #[test]
    fn a_chosen_level_applies_and_clears_the_warning() {
        let dir = tempfile::tempdir().unwrap();
        let store = WorkspaceStore::open(dir.path().join("arrumo.db")).unwrap();
        let automatic = store.render_memory_settings().unwrap();
        assert_eq!(automatic.override_level, None);
        assert_eq!(automatic.effective, automatic.recommended);
        store
            .0
            .execute(
                "INSERT INTO render_settings (id, out_of_memory_at) VALUES (1, 5)",
                [],
            )
            .unwrap();
        assert_eq!(
            store.render_memory_settings().unwrap().out_of_memory_at,
            Some(5)
        );
        let light = store.set_render_memory(Some(RenderMemory::Light)).unwrap();
        assert_eq!(light.effective, RenderMemory::Light);
        assert_eq!(light.out_of_memory_at, None);
        let automatic_again = store.set_render_memory(None).unwrap();
        assert_eq!(automatic_again.effective, automatic.recommended);
    }

    #[test]
    fn a_render_out_of_memory_warns_on_the_run_and_in_settings() {
        use crate::{DraftSettings, RunOptions};
        let dir = tempfile::tempdir().unwrap();
        let mut store = WorkspaceStore::open(dir.path().join("arrumo.db")).unwrap();
        let workspace = store.create("Studio").unwrap().id;
        let draft = store
            .create_video_draft(
                workspace,
                DraftSettings {
                    title: "Talk".into(),
                    intent: "A talk".into(),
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
        let error: Box<dyn Error> = Box::new(OutOfMemory(std::io::Error::other("killed")));
        store
            .fail_generation_with_error(workspace, run, attempt, "Preview failed", &*error)
            .unwrap();
        let last = store
            .generation_activity(workspace, run)
            .unwrap()
            .pop()
            .unwrap();
        assert_eq!(
            (last.state.as_str(), last.kind.as_str()),
            ("failed", "out_of_memory")
        );
        assert!(last.detail.unwrap().contains("Rendering ran out of memory"));
        assert!(
            store
                .render_memory_settings()
                .unwrap()
                .out_of_memory_at
                .is_some()
        );
    }

    #[test]
    fn running_out_of_memory_is_told_apart() {
        let failed = |code: i32| -> std::process::ExitStatus {
            #[cfg(unix)]
            return std::os::unix::process::ExitStatusExt::from_raw(code);
            #[cfg(windows)]
            return std::os::windows::process::ExitStatusExt::from_raw(code as u32);
        };
        #[cfg(unix)]
        assert!(ran_out_of_memory(failed(libc::SIGKILL), ""));
        assert!(ran_out_of_memory(
            failed(256),
            "[h264] Cannot allocate memory"
        ));
        assert!(!ran_out_of_memory(failed(256), "Invalid argument"));
        let wrapped: Box<dyn Error> =
            std::io::Error::other(OutOfMemory(std::io::Error::other("killed"))).into();
        assert!(is_out_of_memory(&*wrapped));
        let plain = ffmpeg_error(failed(256), "FFmpeg failed", "Invalid argument", ["-i"]);
        assert!(!is_out_of_memory(&*plain));
        let short = ffmpeg_error(
            failed(256),
            "FFmpeg failed",
            "Cannot allocate memory",
            ["-i"],
        );
        assert!(is_out_of_memory(&*short));
        assert!(short.to_string().starts_with("Rendering ran out of memory"));
    }
}
