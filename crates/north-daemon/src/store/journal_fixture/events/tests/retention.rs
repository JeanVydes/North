//! Retention and unsigned sequence boundaries.
use super::*;

#[test]
fn disk_bytes_and_recovery_envelope_bytes_are_independent() -> Check {
    let root = tempfile::tempdir()?;
    let case = Case::seeded(&root.path().join("db"))?;
    let first = case.entry(1, Phase::Admitted)?;
    let second = case.entry(2, Phase::Active)?;
    let third = case.entry(3, Phase::Cancelling)?;
    let size = codec::encode_entry(&second)?.len();
    let exact = codec::encode_entry(&first)?
        .len()
        .checked_add(size)
        .ok_or("size")?;
    case.append(&first)?;
    assert!(matches!(
        case.db.append(
            &second,
            case.token,
            Retention {
                bytes: size.checked_sub(1).ok_or("size")?,
                ..FULL
            }
        ),
        Err(DurableStorageError::Capacity { .. })
    ));
    case.db.append(
        &second,
        case.token,
        Retention {
            bytes: exact,
            ..FULL
        },
    )?;
    let wire = codec::encode_record(&second.envelope)?.len();
    let recovered = case.db.tail(
        &case.id,
        case.token,
        Retention {
            bytes: wire,
            ..FULL
        },
    )?;
    assert_eq!(recovered.entries.as_slice(), std::slice::from_ref(&second));
    assert!(matches!(
        case.db.tail(
            &case.id,
            case.token,
            Retention {
                bytes: wire.checked_sub(1).ok_or("wire")?,
                ..FULL
            }
        ),
        Err(DurableStorageError::RecoveryLimit { .. })
    ));
    assert_eq!(case.tail()?.entries, [first, second.clone()]);
    let pair = size
        .checked_add(codec::encode_entry(&third)?.len())
        .ok_or("pair")?;
    case.db.append(
        &third,
        case.token,
        Retention {
            bytes: pair,
            ..FULL
        },
    )?;
    assert_eq!(case.tail()?.entries, [second, third]);
    let end = case.entry(4, terminal())?;
    case.db
        .append(&end, case.token, Retention { count: 1, ..FULL })?;
    assert_eq!(case.tail()?.entries, [end]);
    assert_eq!(case.tail()?.high_water, 4);
    Ok(())
}

#[test]
fn big_endian_sequence_crosses_signed_boundary_then_rejects_exhaustion() -> Check {
    for prior in [u64::try_from(i64::MAX)?, u64::MAX] {
        let root = tempfile::tempdir()?;
        let case = Case::seeded(&root.path().join("db"))?;
        let mut first = case.entry(prior, Phase::Active)?;
        case.db.fenced(&case.id, case.token, |tx| {
            let [p, s, r] = case.db.key(&case.id);
            let seq = prior.to_be_bytes();
            tx.execute(
                "UPDATE resources SET high_water=? WHERE principal=? AND scope=? AND session=?",
                params![seq.as_slice(), p, s, r],
            )
            .map_err(|e| sql(&e))?;
            tx.execute(
                "INSERT INTO journal_events VALUES(?,?,?,?,?)",
                params![p, s, r, seq.as_slice(), codec::encode_entry(&first)?],
            )
            .map_err(|e| sql(&e))?;
            pending::advance(tx, [p, s, r], &first)
        })?;
        if let Some(next) = prior.checked_add(1) {
            let end = case.entry(next, terminal())?;
            case.append(&end)?;
            assert_eq!(case.tail()?.entries, [first, end]);
        } else {
            first.envelope.header.metadata.position.sequence = Sequence::new(1).ok_or("one")?;
            assert!(matches!(
                case.append(&first),
                Err(DurableStorageError::Integrity(_))
            ));
            assert_eq!(case.tail()?.high_water, u64::MAX);
        }
    }
    Ok(())
}

#[test]
fn missing_middle_cannot_be_hidden_by_a_tighter_limit() -> Check {
    let root = tempfile::tempdir()?;
    let path = root.path().join("db");
    let case = Case::seeded(&path)?;
    for (n, phase) in [
        (1, Phase::Admitted),
        (2, Phase::Active),
        (3, Phase::Cancelling),
    ] {
        case.append(&case.entry(n, phase)?)?;
    }
    let before = case.pending()?;
    let raw = Connection::open(&path)?;
    assert_eq!(
        raw.execute(
            "DELETE FROM journal_events WHERE sequence=?",
            [2_u64.to_be_bytes().as_slice()]
        )?,
        1
    );
    let tight = Retention { count: 1, ..FULL };
    assert!(matches!(
        case.db.tail(&case.id, case.token, tight),
        Err(DurableStorageError::Integrity(_))
    ));
    assert!(matches!(
        case.db
            .append(&case.entry(4, terminal())?, case.token, tight),
        Err(DurableStorageError::Integrity(_))
    ));
    assert_eq!(case.pending()?, before);
    Ok(())
}

#[test]
fn corrupt_pending_never_settles_or_advances_high_water() -> Check {
    let root = tempfile::tempdir()?;
    let path = root.path().join("db");
    let case = Case::seeded(&path)?;
    let first = case.entry(1, Phase::Active)?;
    case.append(&first)?;
    let raw = Connection::open(&path)?;
    let stored: Vec<u8> =
        raw.query_row("SELECT entry FROM journal_events", [], |row| row.get(0))?;
    assert_eq!(stored, serde_json::to_vec(&first)?);
    let mut replacement = case.receipt.clone();
    replacement.execution_id = ExecutionId::generate();
    raw.execute(
        "UPDATE pending_executions SET pending=?",
        [codec::encode_record(&replacement)?],
    )?;
    assert!(matches!(
        case.append(&case.entry(2, terminal())?),
        Err(DurableStorageError::Integrity(_))
    ));
    assert_eq!(case.tail()?.high_water, 1);
    assert_eq!(case.tail()?.entries, [first]);
    Ok(())
}

#[test]
fn recovery_detects_checkpoint_rollback_deletion_and_terminal_resurrection() -> Check {
    let root = tempfile::tempdir()?;
    let path = root.path().join("db");
    let case = Case::seeded(&path)?;
    let recover = || {
        case.db
            .recover_fixture(case.id.as_str(), MAX_EVENTS, MAX_BYTES, 8, case.token)
    };
    let admitted = case.entry(1, Phase::Admitted)?;
    case.append(&admitted)?;
    let prior = case.pending()?.ok_or("missing admitted checkpoint")?;
    let active = case.entry(2, Phase::Active)?;
    case.append(&active)?;
    let latest = case.pending()?.ok_or("missing active checkpoint")?;
    assert_eq!(
        recover()?.pending_executions.as_slice(),
        std::slice::from_ref(&latest)
    );
    assert_eq!(latest.execution_id, prior.execution_id);
    assert_ne!(latest.cursor, prior.cursor);
    let raw = Connection::open(&path)?;
    raw.execute(
        "UPDATE pending_executions SET pending=?",
        [codec::encode_record(&prior)?],
    )?;
    assert!(matches!(recover(), Err(DurableStorageError::Integrity(_))));
    raw.execute("DELETE FROM pending_executions", [])?;
    assert!(matches!(recover(), Err(DurableStorageError::Integrity(_))));
    let encoded = codec::encode_record(&latest)?;
    let op_key = codec::encode_record(&latest.key)?;
    let restore = || {
        raw.execute(
            "INSERT INTO pending_executions(principal,scope,session,execution,op_key,pending)
        VALUES('local','test',?,?,?,?)",
            params![
                case.id.as_str(),
                latest.execution_id.as_str(),
                op_key,
                encoded
            ],
        )
    };
    restore()?;
    let end = case.entry(3, terminal())?;
    case.append(&end)?;
    assert_eq!(recover()?.pending_executions.len(), 0);
    restore()?;
    assert!(matches!(recover(), Err(DurableStorageError::Integrity(_))));
    assert_eq!(case.tail()?.entries, [admitted, active, end]);
    Ok(())
}
