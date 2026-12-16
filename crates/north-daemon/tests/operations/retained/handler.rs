//! Typed RAEP fixture descriptor and narrowly scoped result handler.
use super::*;
use north_runtime::{RetainedStatus, supervisor::RetainedReader};
use raep_ports::RuntimeError;

pub(crate) fn read_descriptor<I: JsonSchema, O: JsonSchema>(
    name: ExtensionName,
    version: ContractVersion,
) -> OperationDescriptor {
    OperationDescriptor {
        id: OperationContractId {
            name: name.clone(),
            version,
        },
        title: "Fixture".into(),
        scope: Scope::Extension(name),
        description: None,
        input_schema: SchemaSettings::draft2020_12()
            .into_generator()
            .into_root_schema_for::<I>()
            .into(),
        output_schema: SchemaSettings::draft2020_12()
            .for_serialize()
            .into_generator()
            .into_root_schema_for::<O>()
            .into(),
        resources: vec![ResourceKind::Session],
        requires: CapabilitySet::new(),
        side_effect: SideEffect::ReadOnly,
        mode: InvocationMode::Immediate,
        idempotency: Idempotency::Natural,
    }
}
pub(super) struct BoundRead {
    pub(super) session: SessionId,
    pub(super) execution: ExecutionId,
    pub(super) reader: RetainedReader<Memory>,
}

pub(super) struct ResultRead {
    pub(super) contract: OperationContractId,
    pub(super) current: Arc<OnceLock<BoundRead>>,
    pub(super) reads: Arc<AtomicUsize>,
    pub(super) owner: Owner,
}

impl OperationSpec for ResultRead {
    type Input = String;
    type Output = Option<u16>;

    fn descriptor(&self) -> OperationDescriptor {
        read_descriptor::<String, Option<u16>>(
            self.contract.name.clone(),
            self.contract.version.clone(),
        )
    }
}

impl OperationHandler for ResultRead {
    fn invoke<'a>(
        &'a self,
        ctx: &'a InvocationContext,
        resource: &'a ResourceRef,
        input: String,
    ) -> RuntimeFuture<'a, InvocationOutcome<Option<u16>>> {
        Box::pin(async move {
            self.reads.fetch_add(1, Ordering::SeqCst);
            let bound = self.current.get().ok_or(RuntimeError::NotFound)?;
            if ctx.principal().subject.as_str() != self.owner.principal().as_str()
                || ctx.principal().tenant.is_some()
                || resource != &ResourceRef::Session(bound.session.clone())
                || input != bound.execution.as_str()
            {
                return Err(RuntimeError::NotFound);
            }
            let answer = match bound.reader.read().await {
                Ok(RetainedStatus::Pending) => None,
                Ok(RetainedStatus::Ready(result))
                    if result.contract().as_str() == "fixture.answer:1" =>
                {
                    let data = result
                        .bytes()
                        .try_into()
                        .map_err(|_| RuntimeError::InvalidIdentifier)?;
                    Some(u16::from_be_bytes(data))
                }
                _ => return Err(RuntimeError::NotFound),
            };
            Ok(InvocationOutcome::Returned(answer))
        })
    }
}
