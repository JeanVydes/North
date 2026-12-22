//! Consumer-scoped extension service publication and authentic caller identity.

use async_trait::async_trait;
use north_extension_api::{
    ApiCompatibility, Cardinality, Extension, ExtensionContext, ExtensionError, ExtensionId,
    ExtensionIdentity, ExtensionManifest, ExtensionName, ProvidedService, RequiredService,
    ServiceContract, ServiceId,
};
use north_extension_host::HostError;
use north_extension_host::layout::InstanceRoot;
use north_extension_host::registry::Registration;
use semver::{Version, VersionReq};
use std::collections::BTreeMap;
use std::path::Path;
use std::str::FromStr;
use std::sync::{Arc, Mutex, OnceLock};

type R<T = ()> = Result<T, Box<dyn std::error::Error>>;

static RECORDED: OnceLock<Mutex<Vec<(ExtensionId, String)>>> = OnceLock::new();
static SEEN_PROVIDER: OnceLock<Mutex<Option<ExtensionId>>> = OnceLock::new();

fn recorded() -> &'static Mutex<Vec<(ExtensionId, String)>> {
    RECORDED.get_or_init(|| Mutex::new(Vec::new()))
}

fn seen_provider() -> &'static Mutex<Option<ExtensionId>> {
    SEEN_PROVIDER.get_or_init(|| Mutex::new(None))
}

trait ScopedAudit: Send + Sync {
    fn authenticated_consumer(&self) -> &ExtensionId;
    fn record(&self, note: &str);
}

struct BoundAudit {
    consumer: ExtensionId,
}

impl ScopedAudit for BoundAudit {
    fn authenticated_consumer(&self) -> &ExtensionId {
        &self.consumer
    }
    fn record(&self, note: &str) {
        if let Ok(mut entries) = recorded().lock() {
            entries.push((self.consumer.clone(), note.to_owned()));
        }
    }
}

struct AuditContract;

impl ServiceContract for AuditContract {
    type Service = dyn ScopedAudit;
    const ID: &'static str = "test.scoped.audit";
    const VERSION: &'static str = "0.1.0";
}

struct ScopedProvider {
    publish_twice: bool,
}

#[async_trait]
impl Extension for ScopedProvider {
    async fn initialize(
        &mut self,
        context: &mut ExtensionContext<'_>,
    ) -> Result<(), ExtensionError> {
        let publish = |ctx: &mut ExtensionContext<'_>| {
            ctx.publish_scoped::<AuditContract, _>(|consumer| {
                Arc::new(BoundAudit {
                    consumer: consumer.clone(),
                })
            })
        };
        publish(context)?;
        if self.publish_twice {
            publish(context)?;
        }
        Ok(())
    }
    async fn shutdown(&mut self) -> Result<(), ExtensionError> {
        Ok(())
    }
}

enum LookupMode {
    Require,
    Optional,
    AllWithOrigin,
}

struct Consumer {
    expected: &'static str,
    mode: LookupMode,
}

#[async_trait]
impl Extension for Consumer {
    async fn initialize(
        &mut self,
        context: &mut ExtensionContext<'_>,
    ) -> Result<(), ExtensionError> {
        match self.mode {
            LookupMode::Require => {
                let svc = context.require::<AuditContract>()?;
                verify_and_record(svc.as_ref(), self.expected, "require")
            }
            LookupMode::Optional => {
                let svc = context
                    .optional::<AuditContract>()?
                    .ok_or_else(|| ExtensionError::message("missing optional"))?;
                verify_and_record(svc.as_ref(), self.expected, "optional")
            }
            LookupMode::AllWithOrigin => {
                let all = context.require_all_with_origin::<AuditContract>()?;
                let first = all
                    .first()
                    .ok_or_else(|| ExtensionError::message("missing provider"))?;
                if let Ok(mut slot) = seen_provider().lock() {
                    *slot = Some(first.provider.clone());
                }
                verify_and_record(first.service.as_ref(), self.expected, "all")
            }
        }
    }
    async fn shutdown(&mut self) -> Result<(), ExtensionError> {
        Ok(())
    }
}

fn verify_and_record(
    svc: &dyn ScopedAudit,
    expected: &str,
    label: &str,
) -> Result<(), ExtensionError> {
    if svc.authenticated_consumer().as_str() != expected {
        return Err(ExtensionError::message("consumer identity mismatch"));
    }
    svc.record(label);
    Ok(())
}

fn reg(
    id: &str,
    provides: Option<&str>,
    requires: Option<Cardinality>,
    factory: fn() -> Box<dyn Extension>,
) -> R<Registration> {
    let mut out_provides = BTreeMap::new();
    if let Some(version) = provides {
        out_provides.insert(
            ServiceId::from_str(AuditContract::ID)?,
            ProvidedService::new(Version::parse(version)?),
        );
    }
    let mut out_requires = BTreeMap::new();
    if let Some(cardinality) = requires {
        out_requires.insert(
            ServiceId::from_str(AuditContract::ID)?,
            RequiredService::new(VersionReq::parse("^0.1.0")?, cardinality),
        );
    }
    let manifest = ExtensionManifest::new(
        ExtensionIdentity::new(
            ExtensionId::from_str(id)?,
            ExtensionName::from_str("Test Extension")?,
            Version::new(0, 1, 0),
            None,
            None,
            None,
        ),
        ApiCompatibility::new(Version::new(0, 1, 0)),
        out_provides,
        out_requires,
    );
    Ok(Registration::new(
        manifest,
        None,
        north_extension_host::ManifestDigest::parse_hex("0".repeat(64))?,
        factory,
    ))
}

fn instance_root(dir: &Path) -> R<InstanceRoot> {
    let config = dir.join("north.toml");
    std::fs::write(&config, "[daemon]\n")?;
    let root = InstanceRoot::for_config(&config)?;
    root.ensure_layout()?;
    Ok(root)
}

#[tokio::test]
async fn scoped_service_authenticates_each_consumer_independently() -> R {
    if let Ok(mut entries) = recorded().lock() {
        entries.clear();
    }
    if let Ok(mut slot) = seen_provider().lock() {
        *slot = None;
    }
    let tmp = tempfile::tempdir()?;
    let root = instance_root(tmp.path())?;
    let registrations = vec![
        reg("test.provider", Some("0.1.0"), None, || {
            Box::new(ScopedProvider {
                publish_twice: false,
            })
        })?,
        reg("test.alpha", None, Some(Cardinality::ExactlyOne), || {
            Box::new(Consumer {
                expected: "test.alpha",
                mode: LookupMode::Require,
            })
        })?,
        reg("test.beta", None, Some(Cardinality::ZeroOrOne), || {
            Box::new(Consumer {
                expected: "test.beta",
                mode: LookupMode::Optional,
            })
        })?,
        reg("test.gamma", None, Some(Cardinality::OneOrMore), || {
            Box::new(Consumer {
                expected: "test.gamma",
                mode: LookupMode::AllWithOrigin,
            })
        })?,
    ];

    let running = north_extension_host::initialize_all(
        registrations,
        &root,
        &north_extension_host::NoHostServices,
    )
    .await?;
    running.shutdown().await?;
    assert_eq!(
        seen_provider().lock().map_err(|_| "poisoned")?.clone(),
        Some(ExtensionId::from_str("test.provider")?)
    );
    assert_eq!(
        recorded().lock().map_err(|_| "poisoned")?.clone(),
        vec![
            (ExtensionId::from_str("test.alpha")?, "require".into()),
            (ExtensionId::from_str("test.beta")?, "optional".into()),
            (ExtensionId::from_str("test.gamma")?, "all".into()),
        ]
    );
    Ok(())
}

#[tokio::test]
async fn duplicate_and_undeclared_scoped_publications_are_rejected() -> R {
    let tmp = tempfile::tempdir()?;
    let root = instance_root(tmp.path())?;
    let duplicate = north_extension_host::initialize_all(
        vec![reg("test.dup", Some("0.1.0"), None, || {
            Box::new(ScopedProvider {
                publish_twice: true,
            })
        })?],
        &root,
        &north_extension_host::NoHostServices,
    )
    .await;
    assert!(matches!(duplicate, Err(HostError::Initialization { .. })));

    let undeclared = north_extension_host::initialize_all(
        vec![reg("test.undeclared", None, None, || {
            Box::new(ScopedProvider {
                publish_twice: false,
            })
        })?],
        &root,
        &north_extension_host::NoHostServices,
    )
    .await;
    assert!(matches!(undeclared, Err(HostError::Initialization { .. })));
    Ok(())
}
