//! Test-only Rust composition. The caller-facing RAEP grant stays with the host.
use north_runtime::{ExecutionId, supervisor::behavior::Report};
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Denied;

// A receives only an operation of its permitted input. The issuer binds the
// execution before delivery; A cannot select a different execution or provider.
pub(super) struct Consumer(Arc<dyn Fn(u16) -> Result<u16, Denied> + Send + Sync>);

impl Consumer {
    pub(super) fn run(&self) -> Result<Report, Denied> {
        self.evaluate(21)
    }

    pub(super) fn evaluate(&self, value: u16) -> Result<Report, Denied> {
        (self.0)(value).map(|score| Report { score })
    }
}

// A single typed edge, A -> B, not a policy engine. The host controls this
// edge independently of user -> A. The fixture can exclude one execution.
struct Edge {
    granted: bool,
    excluded: Option<ExecutionId>,
    calls: usize,
}

pub(super) struct Grants(Arc<Mutex<Edge>>);

impl Grants {
    pub(super) fn granted() -> Self {
        Self(Arc::new(Mutex::new(Edge {
            granted: true,
            excluded: None,
            calls: 0,
        })))
    }

    pub(super) fn revoke(&self) {
        if let Ok(mut edge) = self.0.lock() {
            edge.granted = false;
        }
    }

    pub(super) fn calls(&self) -> usize {
        self.0.lock().map_or(usize::MAX, |edge| edge.calls)
    }
}

type Operation = fn(u16) -> u16;

#[derive(Clone)]
pub(super) struct Factory(Arc<Mutex<Edge>>, Operation);

impl Factory {
    pub(super) fn bind(&self, id: ExecutionId) -> Consumer {
        let Self(edge, operation) = self.clone();
        Consumer(Arc::new(move |value| {
            {
                // Linearize this pure call with revocation, not any external effect.
                let mut edge = edge.lock().map_err(|_| Denied)?;
                if !edge.granted || edge.excluded.as_ref() == Some(&id) {
                    return Err(Denied);
                }
                edge.calls = edge.calls.checked_add(1).ok_or(Denied)?;
            }
            Ok(operation(value))
        }))
    }
}

fn compose_with(grants: &Grants, providers: &[Option<Operation>]) -> Option<Factory> {
    // Resolve the only dependency before exposing A. No runtime lookup,
    // registration side effects, or precedence for conflicting contributions.
    let [Some(operation)] = providers else {
        return None;
    };
    Some(Factory(grants.0.clone(), *operation))
}

pub(super) fn compose(grants: &Grants) -> Option<Factory> {
    compose_with(grants, &[Some(|value| value.saturating_mul(2))])
}

#[test]
fn composition_is_atomic_and_checks_live_grants() -> Result<(), Box<dyn std::error::Error>> {
    let grants = Grants::granted();
    let replacement: Operation = |value| value.saturating_add(1);
    assert!(compose_with(&grants, &[]).is_none());
    assert!(compose_with(&grants, &[None]).is_none());
    assert!(compose_with(&grants, &[Some(replacement), Some(replacement)]).is_none());
    assert_eq!(grants.calls(), 0);
    let id = ExecutionId::new("first")?;
    let factory = compose(&grants).ok_or("missing B")?;
    let original = factory.bind(id.clone());
    let alternate = compose_with(&grants, &[Some(replacement)])
        .ok_or("missing substitute")?
        .bind(id.clone());
    assert_eq!(original.run(), Ok(Report { score: 42 }));
    assert_eq!(alternate.run(), Ok(Report { score: 22 }));
    let sibling = factory.bind(ExecutionId::new("second")?);
    grants.0.lock().map_err(|_| "poisoned grant")?.excluded = Some(id);
    assert_eq!(original.run(), Err(Denied));
    assert_eq!(grants.calls(), 2);
    assert_eq!(sibling.run(), Ok(Report { score: 42 }));
    grants.revoke();
    assert_eq!(sibling.run(), Err(Denied));
    assert_eq!(grants.calls(), 3);
    Ok(())
}
