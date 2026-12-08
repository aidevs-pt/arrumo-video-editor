//! Keeps the computer from falling asleep on its own while videos are generating, since sleep
//! pauses a run in the middle of a render or an agent's turn. Only idle sleep is held off: closing
//! the lid or choosing Sleep still sleeps. Released as soon as nothing is generating, including
//! while a run waits for a review.

use std::{path::PathBuf, time::Duration};

use arrumo_workspaces::WorkspaceStore;

/// How often the hold follows the runs.
const CHECK_EVERY: Duration = Duration::from_secs(15);

/// Whether to hold the computer awake now. An unreadable count keeps the current choice.
fn wanted(generating: Option<i64>, held: bool) -> bool {
    generating.map_or(held, |count| count > 0)
}

fn hold() -> keepawake::Result<keepawake::KeepAwake> {
    keepawake::Builder::default()
        .idle(true)
        .reason("Arrumo is generating videos")
        .app_name(arrumo_workspaces::identity().short_name)
        .app_reverse_domain(arrumo_workspaces::identity().identifier)
        .create()
}

/// Follows the runs in the background for as long as the app runs.
pub fn start(database: PathBuf) {
    let _ = std::thread::Builder::new()
        .name("keep-awake".into())
        .spawn(move || {
            let mut store = None;
            let mut held: Option<keepawake::KeepAwake> = None;
            let mut warned = false;
            loop {
                if store.is_none() {
                    store = WorkspaceStore::open(&database).ok();
                }
                let count = store
                    .as_ref()
                    .and_then(|store| store.active_generation_count().ok());
                match (wanted(count, held.is_some()), held.is_some()) {
                    (true, false) => match hold() {
                        Ok(awake) => held = Some(awake),
                        // Some systems have no way to hold sleep off; runs still work.
                        Err(error) if !warned => {
                            warned = true;
                            eprintln!("Arrumo could not keep the computer awake: {error}");
                        }
                        Err(_) => {}
                    },
                    (false, true) => held = None,
                    _ => {}
                }
                std::thread::sleep(CHECK_EVERY);
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hold_follows_whether_anything_is_generating() {
        assert!(wanted(Some(2), false));
        assert!(!wanted(Some(0), true));
        assert!(wanted(None, true));
        assert!(!wanted(None, false));
    }
}
