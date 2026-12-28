//! Real daemon inference host harness for supervised streaming tests.

struct EmptyBlobs;

#[async_trait]
impl norte::BlobStore for EmptyBlobs {
    async fn put(&self, _: &[u8]) -> norte::Result<norte::BlobId> {
        Err(norte::Error::InvalidInput("blobs unavailable".to_owned()))
    }
    async fn get(&self, id: norte::BlobId) -> norte::Result<Vec<u8>> {
        Err(norte::Error::BlobNotFound(id))
    }
    async fn contains(&self, _: norte::BlobId) -> norte::Result<bool> {
        Ok(false)
    }
}

#[path = "streaming_model.rs"]
mod model;

use super::inference::{Activation, InferenceLifetime, InferenceServices, provenance};
use async_trait::async_trait;
pub(super) use model::Script;
use model::ScriptedModel;
use norte_core::{
    GenerationCapabilities, Message, Model, ModelId, ModelRef, ModelRequest, Part, ProviderId,
    Role, TextPart,
};
use north_extension_api::{
    ApiCompatibility, Cardinality, Extension, ExtensionContext, ExtensionError, ExtensionId,
    ExtensionIdentity, ExtensionManifest, ExtensionName, RequiredService, ServiceContract,
    ServiceId,
};
use north_extension_host::layout::InstanceRoot;
use north_extension_host::registry::Registration;
use north_inference_api::{InferenceContract, InferenceRequest, InferenceService};
use north_runtime::supervisor::{BoundModel, SupervisionError, Supervisor};
use north_runtime::{Owner, PrincipalId, ScopeId};
use north_selection::BindingAlias;
use north_store_memory::Memory;
use semver::{Version, VersionReq};
use std::collections::{BTreeMap, BTreeSet};
use std::convert::Infallible;
use std::num::NonZeroUsize;
use std::pin::Pin;
use std::str::FromStr;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

pub(super) type R<T = ()> = Result<T, Box<dyn std::error::Error + Send + Sync>>;
pub(super) const DEADLINE: Duration = Duration::from_secs(5);

static CAPTURED_SERVICE: OnceLock<Mutex<Option<Arc<dyn InferenceService>>>> = OnceLock::new();

fn captured() -> &'static Mutex<Option<Arc<dyn InferenceService>>> {
    CAPTURED_SERVICE.get_or_init(|| Mutex::new(None))
}

struct CaptureConsumer;

#[async_trait]
impl Extension for CaptureConsumer {
    async fn initialize(
        &mut self,
        context: &mut ExtensionContext<'_>,
    ) -> Result<(), ExtensionError> {
        let service = context.require::<InferenceContract>()?;
        if let Ok(mut slot) = captured().lock() {
            *slot = Some(service);
        }
        Ok(())
    }

    async fn shutdown(&mut self) -> Result<(), ExtensionError> {
        Ok(())
    }
}

type WorkerFuture = Pin<
    Box<
        dyn std::future::Future<
                Output = Result<Result<(), SupervisionError<Infallible>>, tokio::task::JoinError>,
            > + Send,
    >,
>;

pub(super) struct Harness {
    pub(super) service: Arc<dyn InferenceService>,
    alias: BindingAlias,
    model: ModelRef,
    pub(super) revoked: CancellationToken,
    stop: CancellationToken,
    running: north_extension_host::RunningExtensions,
    worker: WorkerFuture,
    _tmp: tempfile::TempDir,
}

impl Harness {
    pub(super) async fn start(script: Script) -> R<Self> {
        let tmp = tempfile::tempdir()?;
        let config = tmp.path().join("north.toml");
        std::fs::write(&config, "[daemon]\n")?;
        let root = InstanceRoot::for_config(&config)?;
        root.ensure_layout()?;
        let model_impl = Arc::new(ScriptedModel {
            reference: ModelRef::new(ProviderId::new("provider")?, ModelId::new("model")?),
            capabilities: GenerationCapabilities::default(),
            script,
        });
        let model = model_impl.reference().clone();
        let owner = Owner::new(PrincipalId::new("daemon")?, ScopeId::new("local")?);
        let stop = CancellationToken::new();
        let cap = NonZeroUsize::new(4).ok_or("cap")?;
        let (supervisor, worker) =
            Supervisor::start(Memory::new(), &owner, cap, cap, stop.clone()).await?;
        let alias = BindingAlias::new("primary")?;
        let extension = ExtensionId::from_str("test.consumer")?;
        let bindings = BTreeMap::from([(alias.clone(), BoundModel::new(model_impl, [7; 32]))]);
        let grants = BTreeMap::from([(extension.clone(), BTreeSet::from([alias.clone()]))]);
        let activation = Arc::new(Activation::new());
        activation.activate();
        let revoked = CancellationToken::new();
        let prov = Arc::new(provenance::Provenance::open(Some(tmp.path()))?);
        let services = InferenceServices::new(
            bindings,
            Some(alias.clone()),
            grants,
            supervisor,
            owner,
            InferenceLifetime {
                activation,
                revoked: revoked.clone(),
                provenance: prov,
                blobs: Arc::new(EmptyBlobs),
            },
        )?;
        let required = BTreeMap::from([(
            ServiceId::from_str(InferenceContract::ID)?,
            RequiredService::new(
                VersionReq::parse(&format!("^{}", InferenceContract::VERSION))?,
                Cardinality::ExactlyOne,
            ),
        )]);
        let manifest = ExtensionManifest::new(
            ExtensionIdentity::new(
                extension,
                ExtensionName::from_str("Consumer")?,
                Version::new(0, 1, 0),
                None,
                None,
                None,
            ),
            ApiCompatibility::new(Version::new(0, 1, 0)),
            BTreeMap::new(),
            required,
        );
        let reg = Registration::new(
            manifest,
            None,
            north_extension_host::ManifestDigest::parse_hex("0".repeat(64))?,
            || Box::new(CaptureConsumer),
        );
        let running = north_extension_host::initialize_all(vec![reg], &root, &services).await?;
        let service = captured()
            .lock()
            .map_err(|_| "lock poisoned")?
            .take()
            .ok_or("missing service")?;
        Ok(Self {
            service,
            alias,
            model,
            revoked,
            stop,
            running,
            worker: Box::pin(worker),
            _tmp: tmp,
        })
    }

    pub(super) fn request(&self) -> InferenceRequest {
        let msg = Message::new(Role::User, vec![Part::Text(TextPart::new("hi"))]);
        InferenceRequest {
            binding: self.alias.clone(),
            request: ModelRequest::new(self.model.clone(), vec![msg]),
            continuity: Vec::new(),
        }
    }

    pub(super) async fn shutdown(self) -> R {
        self.running.shutdown().await?;
        self.stop.cancel();
        tokio::time::timeout(DEADLINE, self.worker).await???;
        Ok(())
    }
}
