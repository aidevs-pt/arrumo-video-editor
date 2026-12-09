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
};

use crate::{WorkspaceStore, because, plugin_schema::PluginSandbox, report_error};

/// Files and folders a plugin's folder may hold.
const MAX_ENTRIES: usize = 4096;
/// What a call may hold open at once: files and folders, and the streams it reads and writes
/// them through. A desktop app gets a few hundred open files from the system (256 on macOS),
/// and they are the app's too. A file in use takes up to three of these, itself and a stream
/// each way, so what a backend can count on is 16 files at a time.
pub(crate) const MAX_OPEN: usize = 64;
/// Free space the app keeps on the volume, which the database shares.
const FREE_FLOOR: u64 = 1 << 30;
/// The folder a call may use and what it may keep there.
#[derive(Clone, Debug)]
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
    use std::{
        ffi::CString,
        time::{Duration, Instant},
    };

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
    let started = Instant::now();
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
        let folder = plugin_folder(&root, plugin_id);
        match remove_contents(&folder).and_then(|()| fs::remove_dir(&folder)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                Err(because("Could not remove the plugin's files")(error))
            }
            _ => Ok(()),
        }
    }

    /// For a call that has ended: if its package is no longer the one installed, what the call
    /// left in the plugin's folders goes. The removal took what was there at the time, and a
    /// call that was running then could write after it, also into the folder of a package
    /// installed under the same ID meanwhile.
    pub(crate) fn forget_what_an_outlived_package_left(
        &self,
        plugin_id: &str,
        package_sha256: &str,
        folder: Option<&Scratch>,
    ) {
        match self.installed_plugin_package(plugin_id) {
            Ok(None) => self.forget_removed_plugin_files(plugin_id),
            Ok(Some(installed)) if installed != package_sha256 => {
                if let Some(folder) = folder
                    && folder.folder.exists()
                    && let Err(error) = folder.empty()
                {
                    report_error("plugins", &error, &[("step", "empty an outlived folder")]);
                }
            }
            // Still installed, or unknown: the folder is the package's own.
            _ => {}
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
