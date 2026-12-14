//! Transaction helpers for the isolated recovery ordering fixture.
use super::{Owner, PrincipalId, SessionId, Submission};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

#[derive(Debug, Eq, PartialEq)]
pub(super) struct Target {
    pub(super) owner: Owner,
    pub(super) session: SessionId,
}

pub(super) const HOST: &str = include_str!("../../src/store/schema.sql");
const FIXTURE: &str = "
CREATE TABLE fixture_lease (
 principal TEXT, scope TEXT, session TEXT, holder TEXT, expires INTEGER NOT NULL,
 fence INTEGER NOT NULL CHECK(fence>=0), generation INTEGER NOT NULL CHECK(generation>=0),
 PRIMARY KEY(principal,scope,session),
 FOREIGN KEY(principal,scope,session) REFERENCES sessions
) STRICT, WITHOUT ROWID;
CREATE TABLE fixture_marker (
 principal TEXT, scope TEXT, session TEXT, request TEXT,
 fingerprint TEXT NOT NULL, fence INTEGER NOT NULL, generation INTEGER NOT NULL,
 phase TEXT NOT NULL CHECK(phase IN ('fresh','sealed','consumed')), execution TEXT,
 CHECK((phase='consumed')=(execution IS NOT NULL)),
 PRIMARY KEY(principal,scope,session,request),
 FOREIGN KEY(principal,scope,session) REFERENCES fixture_lease,
 FOREIGN KEY(principal,scope,execution) REFERENCES executions DEFERRABLE INITIALLY DEFERRED
) STRICT, WITHOUT ROWID;
PRAGMA user_version=2;";

pub(super) fn migrate(db: &mut Connection) -> rusqlite::Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if tx.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? != 1 {
        return Err(rusqlite::Error::InvalidQuery);
    }
    tx.execute_batch(FIXTURE)?;
    tx.commit()
}

pub(super) fn create(db: &mut Connection, owner: &Target) -> rusqlite::Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let args = namespace(owner);
    tx.execute("INSERT INTO sessions VALUES(?,?,?,?3,'fp',0)", args)?;
    tx.execute("INSERT INTO fixture_lease VALUES(?,?,?,NULL,0,0,0)", args)?;
    tx.commit()
}

#[derive(Clone, Copy)]
pub(super) struct Tick(pub(super) i64);

#[derive(Debug, Eq, PartialEq, Clone, Copy)]
pub(super) struct Ticket<'a> {
    pub(super) target: &'a Target,
    pub(super) holder: &'a PrincipalId,
    pub(super) fence: i64,
    pub(super) generation: i64,
}

pub(super) fn namespace(target: &Target) -> [&str; 3] {
    [
        target.owner.principal().as_str(),
        target.owner.scope().as_str(),
        target.session.as_str(),
    ]
}

pub(super) fn acquire<'a>(
    db: &Connection,
    owner: &'a Target,
    holder: &'a PrincipalId,
    now: Tick,
) -> rusqlite::Result<Option<Ticket<'a>>> {
    let [p, s, id] = namespace(owner);
    db.query_row(
        "UPDATE fixture_lease SET holder=?3, expires=?4+10,
         fence=CASE WHEN expires>?4 THEN fence ELSE fence+1 END
         WHERE principal=?1 AND scope=?2 AND session=?5 AND (holder=?3 OR expires<=?4)
         RETURNING fence,generation",
        params![p, s, holder.as_str(), now.0, id],
        |row| {
            Ok(Ticket {
                target: owner,
                holder,
                fence: row.get(0)?,
                generation: row.get(1)?,
            })
        },
    )
    .optional()
}

pub(super) fn reserve(
    db: &Connection,
    owner: &Target,
    ticket: Ticket<'_>,
    now: Tick,
    request: &Submission,
) -> rusqlite::Result<usize> {
    let [p, s, id] = namespace(owner);
    if ticket.target != owner || request.session() != Some(&owner.session) {
        return Ok(0);
    }
    let key = request.key().as_str();
    let fp = request.fingerprint().as_str();
    let Ticket {
        fence,
        generation,
        holder,
        ..
    } = ticket;
    db.execute(
        "INSERT INTO fixture_marker
         SELECT principal,scope,session,?7,?8,fence,generation,'fresh',NULL FROM fixture_lease
         JOIN sessions USING(principal,scope,session)
         WHERE principal=?1 AND scope=?2 AND session=?3 AND fence=?4 AND generation=?5
         AND expires>?6 AND holder=?9 AND closed=0 ON CONFLICT DO NOTHING",
        params![p, s, id, fence, generation, now.0, key, fp, holder.as_str()],
    )
}

// Recovery invalidates all old fresh markers even under a renewed fence.
pub(super) fn recover(
    db: &mut Connection,
    owner: &Target,
    ticket: Ticket<'_>,
    now: Tick,
) -> rusqlite::Result<usize> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let [p, s, id] = namespace(owner);
    if ticket.target != owner {
        return Ok(0);
    }
    let changed = tx.execute(
        "UPDATE fixture_lease SET generation=generation+1 WHERE principal=? AND scope=? AND session=?
         AND fence=? AND generation=? AND expires>? AND holder=?",
        params![p,s,id,ticket.fence,ticket.generation,now.0,ticket.holder.as_str()],
    )?;
    if changed == 1 {
        tx.execute(
            "UPDATE fixture_marker SET phase='sealed'
             WHERE principal=? AND scope=? AND session=? AND phase='fresh'",
            [p, s, id],
        )?;
    }
    tx.commit()?;
    Ok(changed)
}

// Returns affected row count, not an effect permit. Exercise an actual
// uniqueness violation after marker consumption to verify rollback.
pub(super) fn consume(
    db: &mut Connection,
    owner: &Target,
    ticket: Ticket<'_>,
    now: Tick,
    request: &Submission,
) -> rusqlite::Result<usize> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let [p, s, id] = namespace(owner);
    let Ticket {
        fence,
        generation,
        holder,
        ..
    } = ticket;
    if ticket.target != owner || request.session() != Some(&owner.session) {
        return Ok(0);
    }
    let key = request.key().as_str();
    let fp = request.fingerprint().as_str();
    let execution = request.execution().as_str();
    let changed = tx.execute(
        "UPDATE fixture_marker SET phase='consumed',execution=?9
         WHERE principal=?1 AND scope=?2 AND session=?3 AND request=?4 AND fingerprint=?5
         AND phase='fresh' AND fence=?6 AND generation=?7 AND EXISTS(
           SELECT 1 FROM fixture_lease JOIN sessions USING(principal,scope,session)
           WHERE principal=?1 AND scope=?2 AND session=?3 AND fence=?6 AND generation=?7
           AND closed=0 AND expires>?8 AND holder=?10)",
        params![
            p,
            s,
            id,
            key,
            fp,
            fence,
            generation,
            now.0,
            execution,
            holder.as_str()
        ],
    )?;
    if changed == 1 {
        tx.execute(
            "INSERT INTO executions VALUES(?,?,?,?,?,?,0,0,'admitted',NULL,NULL)",
            params![p, s, execution, id, key, fp],
        )?;
    }
    tx.commit()?;
    Ok(changed)
}
