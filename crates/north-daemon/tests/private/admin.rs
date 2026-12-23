//! Production administration must reserve every host-provided service.

use super::{AdminAction, parse};
use north_extension_host::HostServiceDeclaration;
use north_inference_api::{InferenceContract, ModelCatalogContract};
use north_operation_api::OperationContract;
use std::ffi::OsString;

type Check = Result<(), Box<dyn std::error::Error>>;

#[test]
fn sync_and_graph_reserve_inference_and_operation_contribution() -> Check {
    let args: Vec<OsString> = ["extensions", "sync", "--config", "north.toml"]
        .iter()
        .map(OsString::from)
        .collect();
    let action = parse(&args)?.ok_or("missing sync action")?;
    let AdminAction::Sync { options, .. } = action else {
        return Err("expected sync".into());
    };
    for declaration in [
        HostServiceDeclaration::new::<ModelCatalogContract>()?,
        HostServiceDeclaration::new::<InferenceContract>()?,
        HostServiceDeclaration::new::<OperationContract>()?,
    ] {
        assert!(options.reserved_services.contains(&declaration));
    }
    let reserved = super::super::reserved_host_services()?;
    assert!(reserved.contains(&HostServiceDeclaration::new::<OperationContract>()?));
    assert!(reserved.contains(&HostServiceDeclaration::new::<InferenceContract>()?));
    Ok(())
}
