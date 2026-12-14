//! Independent embedded consumers; none of their types requires a codec.
//! The host supplies an authorized snapshot, not a store or principal.

use north_runtime::{Change, Cursor, Outcome, Revision, Snapshot, State, Usage};

#[derive(Debug, PartialEq, Eq)]
struct Stale(Revision);

fn at_revision(snapshot: Snapshot, expected: Revision) -> Result<State, Stale> {
    if snapshot.revision() != expected {
        return Err(Stale(snapshot.revision()));
    }
    Ok(snapshot.state())
}

fn latest_position(snapshot: Snapshot, (): ()) -> Cursor {
    snapshot.cursor()
}

#[derive(Clone, Copy)]
enum Direction {
    Input,
    Output,
}

#[derive(Debug, PartialEq, Eq)]
struct Tokens(u64);

fn count(snapshot: Snapshot, direction: Direction) -> Option<Tokens> {
    match direction {
        Direction::Input => snapshot.usage().input(),
        Direction::Output => snapshot.usage().output(),
    }
    .map(Tokens)
}

fn project<I, O>(query: impl FnOnce(Snapshot, I) -> O, snapshot: Snapshot, input: I) -> O {
    query(snapshot, input)
}

#[test]
fn distinct_queries_use_one_revision_without_consuming_observations() {
    let (active, _) = Snapshot::admitted().advance(Change::Start).unwrap();
    let (pending, _) = active.advance(Change::Cancel).unwrap();
    assert_eq!(
        project(at_revision, pending, active.revision()),
        Err(Stale(Revision::new(2)))
    );
    assert_eq!(
        project(at_revision, pending, Revision::new(2)),
        Ok(State::Cancelling)
    );
    assert_eq!(project(latest_position, pending, ()), Cursor::new(1));
}

#[test]
fn adding_a_consumer_preserves_unknown_and_reported_zero() {
    let (active, _) = Snapshot::admitted().advance(Change::Start).unwrap();
    let (done, _) = active
        .advance(Change::Settle(
            Outcome::Completed,
            Usage::new(Some(0), None),
        ))
        .unwrap();
    assert_eq!(project(count, done, Direction::Input), Some(Tokens(0)));
    assert_eq!(project(count, done, Direction::Output), None);
    assert_eq!(project(count, active, Direction::Input), None);
}
