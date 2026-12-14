//! Private local database, exclusive cooperating writer and exact schema.
use std::fs::{File, OpenOptions};
use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, TransactionBehavior, limits::Limit};

use super::{Error, SqliteStore};

pub(super) const SCHEMA: &str = include_str!("schema.sql");
const APPLICATION: i64 = 0x4e52_5448; // NRTH
const VERSION: i64 = 1;
// The main file alone, excluding SQLite's transient rollback journal.
const MAX_FILE_BYTES: u64 = 256 * 1024 * 1024;

/// Release explicitly as well as closing: a concurrent fork can temporarily
/// retain the same open file description even with close-on-exec.
pub(super) struct DatabaseLease(File);

impl Drop for DatabaseLease {
    fn drop(&mut self) {
        // No database connection remains. Closing the handle is still the OS
        // fallback for unlock failure; an uncleared lease fails future opens closed.
        let _unlock = self.0.unlock();
    }
}

impl SqliteStore {
    /// The composition root supplies a path under a private, trusted directory.
    /// Open once before serving. The file lease spans recovery and all work.
    pub(crate) fn open(path: &Path) -> Result<Self, Error> {
        Self::open_with(path, initialize)
    }

    /// Only the isolated combined fixture substitutes a different initializer.
    /// Its database still has exactly one leased connection and the same limits.
    pub(super) fn open_with(
        path: &Path,
        initialize_schema: impl FnOnce(&Connection) -> Result<(), Error>,
    ) -> Result<Self, Error> {
        let lease = lock(path)?;
        if lease.0.metadata()?.len() > MAX_FILE_BYTES {
            return Err(Error::Incompatible);
        }
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW;
        let mut db = Connection::open_with_flags(path, flags)?;
        db.busy_timeout(Duration::ZERO)?;
        db.set_limit(Limit::SQLITE_LIMIT_LENGTH, 131_072)?;
        db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON;")?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        initialize_schema(&tx)?;
        tx.commit()?;
        // One synchronous worker per file. No need for concurrent WAL writers.
        let mode: String = db.query_row("PRAGMA journal_mode=DELETE", [], |r| r.get(0))?;
        if !mode.eq_ignore_ascii_case("delete") {
            return Err(Error::Incompatible);
        }
        db.execute_batch("PRAGMA synchronous=EXTRA;")?;
        let page_size: u32 = db.query_row("PRAGMA page_size", [], |r| r.get(0))?;
        let pages = MAX_FILE_BYTES
            .checked_div(u64::from(page_size))
            .ok_or(Error::Incompatible)?;
        let actual: u32 =
            db.query_row(&format!("PRAGMA max_page_count={pages}"), [], |r| r.get(0))?;
        if u64::from(actual) != pages {
            return Err(Error::Incompatible);
        }
        Ok(Self {
            connection: db.into(),
            _lease: lease,
            #[cfg(test)]
            fixture_mode: super::bridge_schema::Mode::Standalone,
        })
    }
}

fn lock(path: &Path) -> Result<DatabaseLease, Error> {
    if !path.is_absolute() || path.try_exists()? && !path.symlink_metadata()?.is_file() {
        return Err(Error::InvalidPath);
    }
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = match options.create_new(true).open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            if !path.symlink_metadata()?.is_file() {
                return Err(Error::InvalidPath);
            }
            options.create_new(false).open(path)?
        }
        Err(error) => return Err(error.into()),
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = file.metadata()?;
        if meta.nlink() != 1 || meta.mode() & 0o077 != 0 {
            return Err(Error::InvalidPath);
        }
    }
    file.try_lock()?;
    Ok(DatabaseLease(file))
}

fn initialize(db: &Connection) -> Result<(), Error> {
    let app: i64 = db.query_row("PRAGMA application_id", [], |r| r.get(0))?;
    let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    let count: i64 = db.query_row(
        "SELECT count(*) FROM sqlite_schema WHERE sql IS NOT NULL",
        [],
        |r| r.get(0),
    )?;
    match (app, version, count) {
        (0, 0, 0) => {
            db.execute_batch(SCHEMA)?;
            db.pragma_update(None, "application_id", APPLICATION)?;
            db.pragma_update(None, "user_version", VERSION)?;
        }
        (APPLICATION, VERSION, n)
            if usize::try_from(n).ok() == Some(SCHEMA.matches(';').count()) =>
        {
            for ddl in SCHEMA
                .split_terminator(';')
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let found: bool = db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE sql=?1)",
                    [ddl],
                    |r| r.get(0),
                )?;
                if !found {
                    return Err(Error::Incompatible);
                }
            }
        }
        _ => return Err(Error::Incompatible),
    }
    Ok(())
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn owner_releases_lease_even_if_the_open_description_still_has_a_duplicate()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("state");
    let lease = lock(&path)?;
    // On Linux, dup and fork both keep the same flock open description.
    let duplicate = lease.0.try_clone()?;
    assert!(matches!(lock(&path), Err(Error::Lease(_))));
    drop(lease);
    let reopened = lock(&path)?;
    drop(duplicate);
    assert!(matches!(lock(&path), Err(Error::Lease(_))));
    drop(reopened);
    Ok(())
}
