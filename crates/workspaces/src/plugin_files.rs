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
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

use crate::{WorkspaceStore, because, plugin_schema::PluginSandbox, report_error};

/// Files and folders a plugin's folder may hold.
const MAX_ENTRIES: usize = 4096;
/// Files, folders and streams a call may hold open. A desktop app gets a few hundred from the
/// system (256 on macOS), and they are the app's too.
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
        }
        Ok(self.over()?.filter(|over| *over == Over::Disk))
    }

    pub(crate) fn over(&self) -> io::Result<Option<Over>> {
        let measured = because("Could not measure the plugin's folder");
        if !fits(&self.folder, self.max_bytes).map_err(measured)? {
            return Ok(Some(Over::Folder));
        }
        let free = fs4::available_space(&self.folder)
            .map_err(because("Could not read the free disk space"))?;
        Ok((free < self.free_floor).then_some(Over::Disk))
    }

    /// Removes what the folder holds and keeps the folder, so another call of the plugin that
    /// has it open goes on with an empty one. Nothing here follows a link: a link is removed,
    /// never what it points to.
    pub(crate) fn empty(&self) -> io::Result<()> {
        let emptied = || because("Could not empty the plugin's folder");
        for entry in fs::read_dir(&self.folder).map_err(emptied())? {
            let entry = entry.map_err(emptied())?;
            let path = entry.path();
            let removed = if entry.file_type().map_err(emptied())?.is_dir() {
                fs::remove_dir_all(&path)
            } else {
                // On Windows a link to a folder is removed as a folder.
                fs::remove_file(&path).or_else(|_| fs::remove_dir(&path))
            };
            match removed {
                Err(error) if error.kind() != io::ErrorKind::NotFound => {
                    return Err(emptied()(error));
                }
                _ => {}
            }
        }
        Ok(())
    }
}

/// Whether the folder holds no more than its size and its number of entries. It stops counting
/// as soon as it knows, reads sizes only, and lists a folder only if it is one itself, never
/// through a link. A running call can change the folder meanwhile, so what vanished is skipped.
fn fits(folder: &Path, max_bytes: u64) -> io::Result<bool> {
    let gone = |error: &io::Error| error.kind() == io::ErrorKind::NotFound;
    let (mut bytes, mut entries) = (0u64, 0usize);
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
            entries += 1;
            match entry.metadata() {
                Ok(found) if found.is_dir() => folders.push(entry.path()),
                Ok(found) if found.is_file() => bytes = bytes.saturating_add(found.len()),
                Ok(_) => {}
                Err(error) if gone(&error) => {}
                Err(error) => return Err(error),
            }
            if entries > MAX_ENTRIES || bytes > max_bytes {
                return Ok(false);
            }
        }
    }
    Ok(true)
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

    /// Removes every folder of a plugin. Another package that takes its ID later must not find
    /// them.
    pub(crate) fn forget_plugin_files(&self, plugin_id: &str) -> io::Result<()> {
        let Some(root) = self.plugin_files_root() else {
            return Ok(());
        };
        match fs::remove_dir_all(plugin_folder(&root, plugin_id)) {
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
