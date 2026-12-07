//! The database's schema version against this build's migrations. A build never opens data a newer
//! build has migrated, since it can't know what the newer tables mean, and it copies the database
//! aside before it migrates, so data from before an upgrade can be put back.

use std::{
    error::Error,
    fmt,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use rusqlite::Connection;

/// How many copies from before an upgrade are kept, newest first.
const KEPT_COPIES: usize = 3;

/// The database was migrated by a newer version of Arrumo than this one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NewerDatabase {
    pub found: i64,
    pub supported: usize,
}

impl fmt::Display for NewerDatabase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "This data was last used by a newer version of Arrumo (database version {}, this version reads up to {}). Update Arrumo, or install the newer version again.",
            self.found, self.supported
        )
    }
}

impl Error for NewerDatabase {}

/// The newer-database error anywhere in `error`'s chain.
pub fn newer_database<'a>(error: &'a (dyn Error + 'static)) -> Option<&'a NewerDatabase> {
    crate::quiet_process::error_sources(error).find_map(|error| error.downcast_ref())
}

/// Refuses a version this build has no migrations for. rusqlite has no variant for this, so the
/// error travels as a failed conversion of the stored version and is told apart by its type.
pub(crate) fn check(found: i64, supported: usize) -> rusqlite::Result<usize> {
    match usize::try_from(found) {
        Ok(version) if version <= supported => Ok(version),
        _ => Err(rusqlite::Error::ToSqlConversionFailure(Box::new(
            NewerDatabase { found, supported },
        ))),
    }
}

/// The folder that keeps copies of the database from before each upgrade, beside it.
pub fn upgrade_copies(database: &Path) -> PathBuf {
    let mut path = database.as_os_str().to_owned();
    path.push(".upgrades");
    PathBuf::from(path)
}

/// Copies the database at `version` before it is migrated, then keeps only the newest copies. Call
/// while holding the write lock, so the copy is the data the migration starts from.
pub(crate) fn copy_before_upgrade(
    database: &Path,
    version: usize,
) -> Result<PathBuf, Box<dyn Error>> {
    let folder = upgrade_copies(database);
    std::fs::create_dir_all(&folder)?;
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or_default();
    let copy = folder.join(format!("{seconds:011}-v{version}.sqlite"));
    let _ = std::fs::remove_file(&copy);
    // A second connection reads the committed data while this process holds the write lock.
    Connection::open(database)?.execute("VACUUM INTO ?1", [copy.to_string_lossy().as_ref()])?;
    let mut copies: Vec<PathBuf> = std::fs::read_dir(&folder)?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "sqlite")
        })
        .collect();
    copies.sort();
    let surplus = copies.len().saturating_sub(KEPT_COPIES);
    for old in copies.into_iter().take(surplus) {
        let _ = std::fs::remove_file(old);
    }
    Ok(copy)
}
