//! A plugin's own folder: files its backend keeps between calls, through ordinary file calls
//! (WASI 0.2). A plugin has one folder for each workspace and one for the whole app, beside the
//! database and outside what backups archive.
//!
//! The folder is a cache the app keeps within its size, all or nothing: a call that takes it
//! over its size or its number of entries is stopped and the folder is emptied. So the plugin
//! works again on its next call with nothing asked of the creator, and its author handles one
//! case only: a file is missing, make it again. What must last belongs in the plugin's store.
//!
//! The size is what the folder keeps, not what a call can use for a moment: a file the backend
//! deleted and still holds open is on the disk and in no folder. Its time bounds that, and so
//! does the free space the app keeps on the volume, checked as often as the folder.

use std::{
    error::Error,
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

use serde::Serialize;

use crate::{
    WorkspaceStore, because, plugin_activation::NOT_INSTALLED, plugin_schema::PluginSandbox,
    report_error,
};

/// Files and folders a plugin's folder may hold.
const MAX_ENTRIES: usize = 4096;
/// What a call may hold open at once: files and folders, and the streams it reads and writes
/// them through. A desktop app gets a few hundred open files from the system (256 on macOS),
/// and they are the app's too. A file in use takes up to three of these, itself and a stream
/// each way, so what a backend can count on is 16 files at a time.
pub(crate) const MAX_OPEN: usize = 64;
/// Free space the app keeps on the volume, which the database shares.
const FREE_FLOOR: u64 = 1 << 30;
/// How often a running call's folder is measured.
pub(crate) const MEASURE_EVERY: Duration = Duration::from_millis(250);

/// The folder a call may use and what it may keep there.
#[derive(Debug)]
pub(crate) struct Scratch {
    pub(crate) folder: PathBuf,
    pub(crate) max_bytes: u64,
    /// Free space the app keeps on the volume.
    pub(crate) free_floor: u64,
}

/// What a plugin's folders hold: the size of their files and how many files and folders they
/// have. A link counts as an entry, and what it points to does not count.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginFiles {
    pub bytes: u64,
    pub entries: u64,
}

/// Why a call that uses files cannot go on.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Over {
    /// The plugin's own doing: its folder is emptied.
    Folder,
    /// The volume is nearly full, which is not the plugin's doing: nothing is emptied.
    Disk,
}

impl Scratch {
    /// Makes the folder ready for a call. A folder found over its size is emptied here: an
    /// earlier emptying failed, or another call of the plugin filled it.
    pub(crate) fn prepare(&self) -> io::Result<Option<Over>> {
        fs::create_dir_all(&self.folder).map_err(because("Could not make the plugin's folder"))?;
        if self.over()? == Some(Over::Folder) {
            self.empty()?;
            // Still not measurable when empty: nothing a plugin did, so the call cannot run.
            fits(&self.folder, self.max_bytes)
                .map_err(because("Could not measure the plugin's folder"))?;
        }
        Ok(self.over()?.filter(|over| *over == Over::Disk))
    }

    /// A folder that cannot be measured counts as over its size. A backend can make one, with
    /// folders nested until their path is longer than the system reads; left as an error, every
    /// later call would fail the same way. Emptying it is what makes it measurable again.
    pub(crate) fn over(&self) -> io::Result<Option<Over>> {
        if !fits(&self.folder, self.max_bytes).unwrap_or(false) {
            return Ok(Some(Over::Folder));
        }
        let free = fs4::available_space(&self.folder)
            .map_err(because("Could not read the free disk space"))?;
        Ok((free < self.free_floor).then_some(Over::Disk))
    }

    /// Removes what the folder holds and keeps the folder, so another call of the plugin that
    /// has it open goes on with an empty one.
    pub(crate) fn empty(&self) -> io::Result<()> {
        remove_contents(&self.folder).map_err(because("Could not empty the plugin's folder"))
    }
}

/// Removes everything in a folder, whatever a backend left there, and nothing outside it.
///
/// A backend can nest folders deeper than a path can name or than the app has open files for,
/// and another call of the plugin can rearrange the folder meanwhile. So nothing here goes by a
/// path: each name is removed from the folder that holds it, a link is removed and never
/// followed, and a folder inside a folder is first moved to the top. Every folder is then
/// emptied at the top, with two folders open at most however deep the tree was.
#[cfg(unix)]
fn remove_contents(folder: &Path) -> io::Result<()> {
    use rustix::{
        fd::OwnedFd,
        fs::{AtFlags, CWD, Dir, Mode, OFlags, openat, renameat, unlinkat},
    };
    use std::ffi::CString;

    /// How long emptying may take before the folder is left for the next call.
    const EMPTYING: Duration = Duration::from_secs(30);

    fn names(folder: &OwnedFd) -> io::Result<Vec<CString>> {
        let mut names = Vec::new();
        for entry in Dir::read_from(folder)? {
            let name = entry?.file_name().to_owned();
            if !matches!(name.as_bytes(), b"." | b"..") {
                names.push(name);
            }
        }
        Ok(names)
    }
    let a_folder = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let top = openat(CWD, folder, a_folder, Mode::empty())?;
    let started = std::time::Instant::now();
    let mut moved = 0u64;
    loop {
        let here = names(&top)?;
        if here.is_empty() {
            return Ok(());
        }
        if started.elapsed() > EMPTYING {
            return Err(io::Error::other("The folder is still not empty"));
        }
        for name in here {
            // A file or a link goes by its name. A folder does not, and is opened as one.
            if unlinkat(&top, &name, AtFlags::empty()).is_ok() {
                continue;
            }
            // Gone or replaced meanwhile: the next round sees what is there.
            let Ok(inner) = openat(&top, &name, a_folder, Mode::empty()) else {
                continue;
            };
            for child in names(&inner)? {
                if unlinkat(&inner, &child, AtFlags::empty()).is_ok() {
                    continue;
                }
                // A name of ours at the top, or the next one if a backend took it.
                for _ in 0..16 {
                    moved += 1;
                    let to = format!(".emptying-{moved}");
                    if renameat(&inner, &child, &top, to).is_ok() {
                        break;
                    }
                }
            }
            // Fails if something is left in it, which the next round sees.
            let _ = unlinkat(&top, &name, AtFlags::REMOVEDIR);
        }
    }
}

/// On Windows the system's own removal opens each folder from the one that holds it, does not
/// follow links, and is not bounded by the length of a path or the number of open files.
#[cfg(not(unix))]
fn remove_contents(folder: &Path) -> io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let path = entry.path();
        let removed = if entry.file_type()?.is_dir() {
            fs::remove_dir_all(&path)
        } else {
            // A link to a folder is removed as a folder.
            fs::remove_file(&path).or_else(|_| fs::remove_dir(&path))
        };
        match removed {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    Ok(())
}

/// Whether the folder holds no more than its size and its number of entries. It stops counting
/// as soon as it knows.
fn fits(folder: &Path, max_bytes: u64) -> io::Result<bool> {
    let over = |held: &PluginFiles| held.entries > MAX_ENTRIES as u64 || held.bytes > max_bytes;
    measure(folder, over).map(|held| !over(&held))
}

/// Adds up what a folder holds, until `enough` says that is enough. It reads sizes only, and
/// lists a folder only if it is one itself, never through a link. A running call can change the
/// folder meanwhile, so what vanished is skipped.
fn measure(folder: &Path, enough: impl Fn(&PluginFiles) -> bool) -> io::Result<PluginFiles> {
    let gone = |error: &io::Error| error.kind() == io::ErrorKind::NotFound;
    let mut held = PluginFiles::default();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(folder) = folders.pop() {
        let listing = match fs::read_dir(&folder) {
            Ok(listing) => listing,
            Err(error) if gone(&error) => continue,
            Err(error) => return Err(error),
        };
        for entry in listing {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) if gone(&error) => continue,
                Err(error) => return Err(error),
            };
            held.entries += 1;
            match entry.metadata() {
                Ok(found) if found.is_dir() => folders.push(entry.path()),
                Ok(found) if found.is_file() => held.bytes = held.bytes.saturating_add(found.len()),
                Ok(_) => {}
                Err(error) if gone(&error) => {}
                Err(error) => return Err(error),
            }
            if enough(&held) {
                return Ok(held);
            }
        }
    }
    Ok(held)
}

impl WorkspaceStore {
    /// Where every plugin's folders are, or nothing for a database that is not a file.
    fn plugin_files_root(&self) -> Option<PathBuf> {
        let database = self.0.path().filter(|path| !path.is_empty())?;
        let mut root = std::ffi::OsString::from(database);
        root.push(".plugin-files");
        Some(PathBuf::from(root))
    }

    /// The folder of one plugin in one workspace, or for the whole app, if its backend
    /// declared `files`.
    pub(crate) fn plugin_scratch(
        &self,
        plugin_id: &str,
        workspace_id: Option<i64>,
        sandbox: &PluginSandbox,
    ) -> io::Result<Option<Scratch>> {
        if sandbox.files.is_none() {
            return Ok(None);
        }
        let root = self
            .plugin_files_root()
            .ok_or_else(|| io::Error::other("A plugin's files need a database that is a file"))?;
        let declared = sandbox
            .limits
            .as_ref()
            .and_then(|limits| limits.scratch_mib);
        let mib = declared.unwrap_or(PluginSandbox::SCRATCH_MIB);
        Ok(Some(Scratch {
            folder: plugin_folder(&root, plugin_id).join(match workspace_id {
                Some(workspace_id) => format!("workspace-{workspace_id}"),
                None => "app".into(),
            }),
            max_bytes: u64::from(mib) << 20,
            free_floor: FREE_FLOOR,
        }))
    }

    /// What a plugin's folders hold, in every workspace and for the whole app.
    pub fn plugin_files(&self, plugin_id: &str) -> Result<PluginFiles, Box<dyn Error>> {
        let mut held = PluginFiles::default();
        for folder in self.plugin_folders(plugin_id)? {
            let found = measure(&folder, |_| false)
                .map_err(because("Could not measure the plugin's files"))?;
            held.bytes = held.bytes.saturating_add(found.bytes);
            held.entries = held.entries.saturating_add(found.entries);
        }
        Ok(held)
    }

    /// Empties every folder of a plugin and keeps the folders, as when a call takes one over its
    /// size, and says what they hold after: what a call that runs meanwhile writes stays.
    pub fn clear_plugin_files(&self, plugin_id: &str) -> Result<PluginFiles, Box<dyn Error>> {
        for folder in self.plugin_folders(plugin_id)? {
            remove_contents(&folder).map_err(because("Could not clear the plugin's files"))?;
        }
        self.plugin_files(plugin_id)
    }

    /// The folders a known plugin's calls use: the app's and each workspace's.
    fn plugin_folders(&self, plugin_id: &str) -> Result<Vec<PathBuf>, Box<dyn Error>> {
        if let Err(error) = self.plugin_manifest(plugin_id) {
            return Err(match error.downcast_ref::<rusqlite::Error>() {
                Some(rusqlite::Error::QueryReturnedNoRows) => {
                    io::Error::new(io::ErrorKind::NotFound, NOT_INSTALLED).into()
                }
                _ => error,
            });
        }
        let Some(root) = self.plugin_files_root() else {
            return Ok(Vec::new());
        };
        let listing = match fs::read_dir(plugin_folder(&root, plugin_id)) {
            Ok(listing) => listing,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(because("Could not read the plugin's files")(error).into()),
        };
        let mut folders = Vec::new();
        for entry in listing {
            let entry = entry.map_err(because("Could not read the plugin's files"))?;
            let name = entry.file_name();
            let scope = name.to_str().is_some_and(|name| {
                name == "app"
                    || name
                        .strip_prefix("workspace-")
                        .is_some_and(|id| id.parse::<i64>().is_ok())
            });
            if scope && entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                folders.push(entry.path());
            }
        }
        Ok(folders)
    }

    /// Removes every folder of a plugin. Another package that takes its ID later must not find
    /// them.
    pub(crate) fn forget_plugin_files(&self, plugin_id: &str) -> io::Result<()> {
        let Some(root) = self.plugin_files_root() else {
            return Ok(());
        };
        let folder = plugin_folder(&root, plugin_id);
        match remove_contents(&folder).and_then(|()| fs::remove_dir(&folder)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                Err(because("Could not remove the plugin's files")(error))
            }
            _ => Ok(()),
        }
    }

    /// [`Self::forget_plugin_files`] for a removal, which the database already decided: a
    /// failure is reported, and the folders are removed before the ID is installed again.
    pub(crate) fn forget_removed_plugin_files(&self, plugin_id: &str) {
        if let Err(error) = self.forget_plugin_files(plugin_id) {
            report_error("plugins", &error, &[("step", "remove files")]);
        }
    }
}

/// A plugin's ID can be a name Windows reserves (`con`, `nul`), so it never names a folder alone.
fn plugin_folder(root: &Path, plugin_id: &str) -> PathBuf {
    root.join(format!("plugin-{plugin_id}"))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    const MANIFEST: &str = r#"{
        "schemaVersion": 1, "id": "ID", "name": "Fixture", "description": "Fixture",
        "capabilities": {"transcription": {"name": "Transcription", "description": "Fixture"}}
    }"#;

    /// A database that is a file, with two plugins that have kept files, and a file outside
    /// every plugin folder that a link points to.
    fn studio() -> (tempfile::TempDir, WorkspaceStore, PathBuf) {
        let home = tempfile::tempdir().unwrap();
        let store = WorkspaceStore::open(home.path().join("arrumo.db")).unwrap();
        for id in ["fixture-kept", "fixture-other"] {
            let manifest = MANIFEST.replace("ID", id);
            store.install_plugin_manifest(manifest.as_bytes()).unwrap();
        }
        let root = home.path().join("arrumo.db.plugin-files");
        let kept = root.join("plugin-fixture-kept");
        fs::create_dir_all(kept.join("app/deep")).unwrap();
        fs::create_dir_all(kept.join("workspace-1")).unwrap();
        fs::write(kept.join("app/note.txt"), "hello").unwrap();
        fs::write(kept.join("app/deep/more.txt"), "world!").unwrap();
        fs::write(kept.join("workspace-1/cut.txt"), "1234567").unwrap();
        // What the plugin folder holds beside its scopes is not the plugin's files.
        fs::write(kept.join("app-notes.txt"), "not a scope").unwrap();
        fs::create_dir_all(kept.join("workspace-x")).unwrap();
        fs::write(kept.join("workspace-x/odd.txt"), "not a scope").unwrap();
        fs::create_dir_all(root.join("plugin-fixture-other/app")).unwrap();
        fs::write(root.join("plugin-fixture-other/app/theirs.txt"), "theirs").unwrap();
        let outside = home.path().join("outside.txt");
        fs::write(&outside, vec![b'x'; 4096]).unwrap();
        const NEEDED: &str =
            "this test makes a link: on Windows it needs Developer Mode or an administrator";
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, kept.join("app/to-outside")).expect(NEEDED);
        #[cfg(windows)]
        std::os::windows::fs::symlink_file(&outside, kept.join("app/to-outside")).expect(NEEDED);
        (home, store, kept)
    }

    #[test]
    fn a_plugin_holds_what_its_folders_hold_in_every_workspace_without_following_links() {
        let (_home, store, _) = studio();
        // Three files, a folder and a link: the link counts, what it points to does not.
        assert_eq!(
            store.plugin_files("fixture-kept").unwrap(),
            PluginFiles {
                bytes: 5 + 6 + 7,
                entries: 5
            }
        );
        let other = store.plugin_files("fixture-other").unwrap();
        assert_eq!(other.bytes, 6);
    }

    #[test]
    fn clearing_empties_every_folder_of_the_plugin_and_nothing_else() {
        let (home, store, kept) = studio();
        assert_eq!(
            store.clear_plugin_files("fixture-kept").unwrap(),
            PluginFiles::default()
        );
        for scope in ["app", "workspace-1"] {
            assert_eq!(
                fs::read_dir(kept.join(scope)).unwrap().count(),
                0,
                "{scope}"
            );
        }
        assert_eq!(
            fs::read(home.path().join("outside.txt")).unwrap().len(),
            4096
        );
        assert!(kept.join("app-notes.txt").exists());
        assert!(kept.join("workspace-x/odd.txt").exists());
        assert_eq!(store.plugin_files("fixture-other").unwrap().bytes, 6);
        // Cleared again, nothing changes.
        store.clear_plugin_files("fixture-kept").unwrap();
    }

    #[test]
    fn a_plugin_that_kept_nothing_holds_nothing_and_an_unknown_one_is_refused() {
        let store = WorkspaceStore::open(":memory:").unwrap();
        let manifest = MANIFEST.replace("ID", "fixture-kept");
        store.install_plugin_manifest(manifest.as_bytes()).unwrap();
        assert_eq!(
            store.plugin_files("fixture-kept").unwrap(),
            PluginFiles::default()
        );
        assert_eq!(
            store.clear_plugin_files("fixture-kept").unwrap(),
            PluginFiles::default()
        );
        for refused in [
            store.plugin_files("missing").unwrap_err(),
            store.clear_plugin_files("missing").unwrap_err(),
        ] {
            assert_eq!(refused.to_string(), NOT_INSTALLED);
        }
    }
}
