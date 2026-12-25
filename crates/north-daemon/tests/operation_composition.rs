//! Exercise staged operation registration through the extension host.
#![cfg(target_os = "linux")]

#[allow(
    dead_code,
    reason = "shared retention module; this composition only constructs its typed defaults"
)]
#[path = "../src/retention.rs"]
mod retention;

#[allow(
    dead_code,
    reason = "the operation module also defines the daemon's combined host services"
)]
#[path = "../src/service/operations.rs"]
mod operations;

mod inference {
    use north_extension_api::ExtensionId;
    use north_extension_host::{
        HostError, HostServiceDeclaration, HostServiceSet, HostServiceSource,
    };
    use north_runtime::Store;
    use std::collections::BTreeSet;
    use std::marker::PhantomData;

    pub(crate) struct InferenceServices<S: Store>(PhantomData<fn() -> S>);

    impl<S: Store + Send + Sync> HostServiceSource for InferenceServices<S> {
        fn provided(&self) -> BTreeSet<HostServiceDeclaration> {
            BTreeSet::new()
        }

        fn services_for(&self, _: &ExtensionId) -> Result<HostServiceSet, HostError> {
            Ok(HostServiceSet::new())
        }
    }
}

#[path = "private/operation_composition.rs"]
mod cases;
