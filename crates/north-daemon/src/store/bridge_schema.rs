//! One disposable format for host + journal + admission proofs.
//! Neither existing database is eligible for conversion. A different proof
//! layout is a different fixture, not a migration or a recovery capability.

use super::{Error, SqliteStore, journal_fixture::schema as journal, schema::SCHEMA};
use rusqlite::Connection;
use std::path::Path;

const APPLICATION: i64 = 0x4e52_4246; // NRBF
const VERSION: i64 = 1;

/// Select guarded admission only for the combined disposable format.
#[derive(PartialEq, Eq)]
pub(super) enum Mode {
    Standalone,
    Guarded,
}

/// The bridge owns its static DDL. Accept only semicolon-terminated CREATE
/// statements without embedded semicolons, as in the two existing schemas.
pub(super) fn open(path: &Path, bridge_ddl: &'static str) -> Result<SqliteStore, Error> {
    let mut store = SqliteStore::open_with(path, |db| initialize(db, bridge_ddl))?;
    store.fixture_mode = Mode::Guarded;
    Ok(store)
}

fn initialize(db: &Connection, bridge: &str) -> Result<(), Error> {
    let app: i64 = db.query_row("PRAGMA application_id", [], |row| row.get(0))?;
    let version: i64 = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    let objects = count(db)?;
    if !bridge.trim_end().ends_with(';') {
        return Err(Error::Incompatible);
    }
    let ddl = [SCHEMA, journal::DDL, bridge];
    match (app, version, objects) {
        (0, 0, 0) => {
            for source in ddl {
                for statement in statements(source) {
                    if !statement.starts_with("CREATE ") {
                        return Err(Error::Incompatible);
                    }
                    db.execute(statement, [])?;
                }
            }
            db.execute("INSERT INTO clock VALUES(1,0,0)", [])?;
            db.pragma_update(None, "application_id", APPLICATION)?;
            db.pragma_update(None, "user_version", VERSION)?;
        }
        (APPLICATION, VERSION, _) => {}
        _ => return Err(Error::Incompatible),
    }
    validate(db, ddl)?;
    journal::checked_clock(db).map_err(|_| Error::Incompatible)?;
    Ok(())
}

fn statements(source: &str) -> impl Iterator<Item = &str> {
    source
        .split_terminator(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn count(db: &Connection) -> Result<usize, Error> {
    let n: i64 = db.query_row(
        "SELECT count(*) FROM sqlite_schema WHERE sql IS NOT NULL",
        [],
        |row| row.get(0),
    )?;
    usize::try_from(n).map_err(|_| Error::Incompatible)
}

fn validate(db: &Connection, sources: [&str; 3]) -> Result<(), Error> {
    let mut expected = std::collections::BTreeSet::new();
    for source in sources {
        if statements(source).next().is_none() {
            return Err(Error::Incompatible);
        }
        for statement in statements(source) {
            if !expected.insert(statement) {
                return Err(Error::Incompatible);
            }
        }
    }
    if count(db)? != expected.len() {
        return Err(Error::Incompatible);
    }
    for ddl in expected {
        let present: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE sql=?)",
            [ddl],
            |row| row.get(0),
        )?;
        if !present {
            return Err(Error::Incompatible);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    use super::super::bridge::{self, DDL};
    use north_runtime::{Owner, PrincipalId, ScopeId, SessionId};
    type Check = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn all_three_formats_are_disjoint_and_reopen_only_as_themselves() -> Check {
        let temp = tempfile::tempdir()?;
        let host = temp.path().join("host");
        let journal_path = temp.path().join("journal");
        let bound = temp.path().join("bound");
        assert!(SqliteStore::open(&host)?.fixture_mode == Mode::Standalone);
        drop(journal::open(&journal_path)?);
        // A fixture file may otherwise fail the private-mode check before
        // the other opener gets to inspect its application identifier.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&journal_path, std::fs::Permissions::from_mode(0o600))?;
        }
        assert!(open(&bound, DDL)?.fixture_mode == Mode::Guarded);
        assert!(matches!(open(&host, DDL), Err(Error::Incompatible)));
        assert!(matches!(open(&journal_path, DDL), Err(Error::Incompatible)));
        assert!(matches!(
            SqliteStore::open(&bound),
            Err(Error::Incompatible)
        ));
        assert!(journal::open(&bound).is_err());
        assert!(journal::open(&host).is_err());
        assert!(matches!(
            SqliteStore::open(&journal_path),
            Err(Error::Incompatible)
        ));
        assert!(SqliteStore::open(&host)?.fixture_mode == Mode::Standalone);
        drop(journal::open(&journal_path)?);
        assert!(open(&bound, DDL)?.fixture_mode == Mode::Guarded);
        Ok(())
    }

    #[test]
    fn one_lease_and_one_commit_cover_both_namespaces() -> Check {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("combined");
        let store = open(&path, DDL)?;
        assert!(matches!(open(&path, DDL), Err(Error::Lease(_))));
        assert!(matches!(SqliteStore::open(&path), Err(Error::Lease(_))));
        {
            let mut db = store.connection.lock().map_err(|_| "poisoned")?;
            let tx = db.transaction()?;
            tx.execute(
                "INSERT INTO sessions VALUES('p','s','id','request','fp',0)",
                [],
            )?;
            tx.execute("UPDATE clock SET millis=5", [])?;
            let owner = Owner::new(PrincipalId::new("p")?, ScopeId::new("s")?);
            bridge::register(&tx, &owner, &SessionId::new("id")?)?;
            tx.rollback()?;
        }
        drop(store);
        let store = open(&path, DDL)?;
        let db = store.connection.lock().map_err(|_| "poisoned")?;
        let clean: bool = db.query_row(
            "SELECT millis=0 AND NOT EXISTS(SELECT 1 FROM sessions)
             AND NOT EXISTS(SELECT 1 FROM bridge_sessions) FROM clock WHERE slot=1",
            [],
            |row| row.get(0),
        )?;
        assert!(clean);
        Ok(())
    }

    #[test]
    fn failed_bootstrap_is_atomic_and_drift_never_repairs_itself() -> Check {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("combined");
        assert!(open(&path, "CREATE TABLE test (id INTEGER); COMMIT;").is_err());
        assert_eq!(count(&Connection::open(&path)?)?, 0);
        for (index, sql) in [
            "DROP TABLE bridge_markers",
            "CREATE TABLE extra (id INTEGER)",
            "DROP TABLE bridge_markers; CREATE TABLE bridge_markers (id TEXT PRIMARY KEY) STRICT",
            "DELETE FROM clock",
            "PRAGMA user_version=2",
            "PRAGMA application_id=0",
            "INSERT INTO resources(principal,scope,session,token) VALUES('p','s','id',1)",
        ]
        .into_iter()
        .enumerate()
        {
            let file = temp.path().join(index.to_string());
            drop(open(&file, DDL)?);
            Connection::open(&file)?.execute_batch(sql)?;
            assert!(matches!(open(&file, DDL), Err(Error::Incompatible)));
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn symlink_and_hardlink_are_not_alternate_lease_names() -> Check {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("private");
        let link = temp.path().join("alias");
        drop(open(&path, DDL)?);
        std::os::unix::fs::symlink(&path, &link)?;
        assert!(matches!(open(&link, DDL), Err(Error::InvalidPath)));
        std::fs::hard_link(&path, temp.path().join("other"))?;
        assert!(matches!(open(&path, DDL), Err(Error::InvalidPath)));
        Ok(())
    }
}
