//! RAEP's reference host owns sessions only. Both handlers reach one volatile
//! North supervisor. This does not enable daemon operations or durable recovery.
use super::*;
use raep_client::Client;
use raep_conformance::reference_runtime::ReferenceRuntime;
use raep_http::auth::AuthError;
use raep_net::{Endpoint, NetworkCarrier};
use raep_ports::{
    Authentication, Authenticator, Authorization, Authorizer, BoxFuture, InvocationContext,
    OperationHandler, OperationSpec, RuntimeError, RuntimeFuture, ScopeCheck,
};
use raep_server::{OperationRegistry, ProtocolServer, ServerConfig};
use raep_types::{
    AgentId, AttachAccess, AttachRequest, Attachment, CapabilitySet, ClientId, ContractVersion,
    Envelope, ErrorCode, ExtensionName, Frame, FrameId, Idempotency, InvocationId, InvocationMode,
    InvocationOutcome, InvokeRequest, Negotiate, OperationContractId, OperationDescriptor,
    Principal, Request, ResourceKind, ResourceRef, Response, Scope, SessionTarget, SideEffect,
    StandardErrorCode, StandardScope, SubjectId,
};
use schemars::generate::SchemaSettings;
use std::convert::Infallible;
use tokio::net::TcpListener;

const WHO: &str = "consumer";
const READ: &str = "probe.inspect";
const START: &str = "probe.start";

struct Access(Arc<AtomicUsize>);

impl Authenticator for Access {
    type Error = AuthError;
    fn authenticate<'a>(
        &'a self,
        token: &'a str,
    ) -> BoxFuture<'a, Result<Authentication, AuthError>> {
        Box::pin(async move {
            let subject = match token {
                "owner-token" => WHO,
                "other-token" => "other",
                _ => return Err(AuthError::Invalid),
            };
            Ok(Authentication {
                principal: Principal {
                    subject: SubjectId::new(subject).map_err(|_| AuthError::Invalid)?,
                    tenant: None,
                },
                expires_at_millis: None,
            })
        })
    }
    fn refresh<'a>(&'a self, token: &'a str) -> BoxFuture<'a, Result<Authentication, AuthError>> {
        self.authenticate(token)
    }
}

impl Authorizer for Access {
    type Error = Infallible;
    fn authorize<'a>(
        &'a self,
        principal: &'a Principal,
        check: &'a ScopeCheck,
    ) -> BoxFuture<'a, Result<Authorization, Infallible>> {
        Box::pin(async move {
            let allowed = match (&check.operation, &check.scope, &check.resource) {
                (None, Scope::Standard(StandardScope::Control), ResourceRef::Agent(id)) => {
                    id.as_str() == "demo"
                }
                (None, Scope::Standard(StandardScope::Observe), ResourceRef::Session(_)) => true,
                (Some(op), Scope::Extension(name), ResourceRef::Session(_))
                    if name == &op.name && op.version.as_str() == "1" =>
                {
                    if name.as_str() == READ && principal.subject.as_str() == "other" {
                        self.0.fetch_add(1, Ordering::SeqCst);
                    }
                    matches!(name.as_str(), READ | START)
                        && principal.subject.as_str() == WHO
                        && principal.tenant.is_none()
                }
                _ => false,
            };
            Ok(if allowed {
                Authorization::Allowed
            } else {
                Authorization::Denied {
                    reason: "not granted".into(),
                }
            })
        })
    }
}

fn contract(name: &str) -> Check<OperationContractId> {
    Ok(OperationContractId {
        name: ExtensionName::new(name)?,
        version: ContractVersion::new("1")?,
    })
}

struct Start {
    runtime: Supervisor<Memory>,
    runs: Arc<AtomicUsize>,
    entered: Arc<Notify>,
    release: Arc<Notify>,
}

struct Inspect {
    reader: ObservationReader<Memory>,
    calls: Arc<AtomicUsize>,
}

struct Operation<T>(OperationContractId, T);
impl<T> OperationSpec for Operation<T> {
    type Input = String;
    type Output = String;
    fn descriptor(&self) -> OperationDescriptor {
        let read = self.0.name.as_str() == READ;
        let schema = SchemaSettings::draft2020_12()
            .into_generator()
            .into_root_schema_for::<String>();
        OperationDescriptor {
            id: self.0.clone(),
            title: "Volatile probe".into(),
            scope: Scope::Extension(self.0.name.clone()),
            description: None,
            input_schema: schema.clone().into(),
            output_schema: schema.into(),
            resources: vec![ResourceKind::Session],
            requires: CapabilitySet::new(),
            side_effect: if read {
                SideEffect::ReadOnly
            } else {
                SideEffect::Mutating
            },
            mode: InvocationMode::Immediate,
            idempotency: if read {
                Idempotency::Natural
            } else {
                Idempotency::None
            },
        }
    }
}

fn owner(ctx: &InvocationContext) -> Result<Owner, RuntimeError> {
    let who = PrincipalId::new(ctx.principal().subject.as_str())
        .map_err(|_| RuntimeError::InvalidIdentifier)?;
    Ok(Owner::new(
        who,
        ScopeId::new("local").map_err(|_| RuntimeError::InvalidIdentifier)?,
    ))
}

impl OperationHandler for Operation<Start> {
    fn invoke<'a>(
        &'a self,
        ctx: &'a InvocationContext,
        resource: &'a ResourceRef,
        input: String,
    ) -> RuntimeFuture<'a, InvocationOutcome<String>> {
        Box::pin(async move {
            let ResourceRef::Session(session) = resource else {
                return Err(RuntimeError::NotFound);
            };
            if input != "run" {
                return Err(RuntimeError::InvalidIdentifier);
            }
            // The fixture has one fixed input. Use a disjoint key per session and
            // invocation; no stable-key retry or asynchronous RAEP adoption.
            let request = ticket(&format!(
                "probe:{}:{}",
                session.as_str(),
                ctx.invocation().as_str()
            ))
            .map_err(|_| RuntimeError::InvalidIdentifier)?;
            let runs = self.1.runs.clone();
            let entered = self.1.entered.clone();
            let release = self.1.release.clone();
            let id = admit(&self.1.runtime, &owner(ctx)?, request, move |_| {
                Box::pin(async move {
                    runs.fetch_add(1, Ordering::SeqCst);
                    entered.notify_one();
                    release.notified().await;
                    Some(Report { score: 42 })
                })
            })
            .await
            .map_err(|_| RuntimeError::NotFound)?;
            Ok(InvocationOutcome::Returned(id.into_string()))
        })
    }
}

impl OperationHandler for Operation<Inspect> {
    fn invoke<'a>(
        &'a self,
        ctx: &'a InvocationContext,
        resource: &'a ResourceRef,
        input: String,
    ) -> RuntimeFuture<'a, InvocationOutcome<String>> {
        self.1.calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            let ResourceRef::Session(session) = resource else {
                return Err(RuntimeError::NotFound);
            };
            if !input.starts_with(&format!("probe:{}:", session.as_str())) {
                return Err(RuntimeError::NotFound);
            }
            let id = ExecutionId::new(input).map_err(|_| RuntimeError::InvalidIdentifier)?;
            let who = owner(ctx)?;
            let report = result(&self.1.reader, &who, &id)
                .await
                .map_err(|_| RuntimeError::NotFound)?;
            let state = if let Some(r) = report {
                format!("completed:{}", r.score)
            } else {
                let event = self
                    .1
                    .reader
                    .next(&who, &id, Cursor::new(0))
                    .await
                    .map_err(|_| RuntimeError::NotFound)?;
                if !matches!(event, Some((_, Observation::Started))) {
                    return Err(RuntimeError::NotFound);
                }
                "started".into()
            };
            Ok(InvocationOutcome::Returned(state))
        })
    }
}

#[path = "socket.rs"]
mod socket;
