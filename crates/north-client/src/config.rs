//! Validated, credential-free configuration for [`crate::NorthClient`].

use north_domain::{AdvertisedCapability, ClientId, ExtensionName};
use std::num::NonZeroUsize;

/// Default confirmation and correlation window size.
pub const DEFAULT_CONFIRM_WINDOW: usize = 16;
/// Default upper bound on buffered early events racing ahead of a correlated reply.
pub const DEFAULT_MAX_EARLY_EVENTS: usize = 4_096;
/// Default upper bound on encoded bytes held in the early-event buffer.
pub const DEFAULT_MAX_EARLY_BYTES: usize = 4 * 1024 * 1024;
/// Default upper bound on UTF-8 bytes accepted for a raw invocation input payload.
pub const DEFAULT_MAX_RAW_INPUT_BYTES: usize = 1024 * 1024;

/// Client negotiation and buffering configuration.
///
/// Contains no credentials, transport endpoints, or presentation preferences.
/// Credentials belong exclusively to the transport layer that creates a
/// [`raep_client::Carrier`].
#[derive(Clone, Debug)]
pub struct ClientConfig {
    client_id: ClientId,
    offers: Vec<AdvertisedCapability>,
    confirm_window: NonZeroUsize,
    max_early_events: NonZeroUsize,
    max_early_bytes: NonZeroUsize,
}

impl Default for ClientConfig {
    fn default() -> Self {
        Self {
            client_id: ClientId::generate(),
            offers: Vec::new(),
            confirm_window: NonZeroUsize::new(DEFAULT_CONFIRM_WINDOW).unwrap_or(NonZeroUsize::MIN),
            max_early_events: NonZeroUsize::new(DEFAULT_MAX_EARLY_EVENTS)
                .unwrap_or(NonZeroUsize::MIN),
            max_early_bytes: NonZeroUsize::new(DEFAULT_MAX_EARLY_BYTES)
                .unwrap_or(NonZeroUsize::MIN),
        }
    }
}

impl ClientConfig {
    /// Creates a configuration with an explicit client identity and default bounds.
    #[must_use]
    pub fn with_client_id(client_id: ClientId) -> Self {
        Self {
            client_id,
            ..Self::default()
        }
    }

    /// Offers an explicit RAEP capability or extension mechanism during negotiation.
    ///
    /// Duplicates are ignored while preserving insertion order. Offering a
    /// mechanism never grants host authority.
    #[must_use]
    pub fn offer(mut self, capability: AdvertisedCapability) -> Self {
        if !self.offers.contains(&capability) {
            self.offers.push(capability);
        }
        self
    }

    /// Offers an extension capability by validated name.
    #[must_use]
    pub fn offer_extension(self, name: ExtensionName) -> Self {
        self.offer(AdvertisedCapability::Extension(name))
    }

    /// Sets the RAEP confirmation and pending-request window bound.
    #[must_use]
    pub fn with_confirm_window(mut self, window: NonZeroUsize) -> Self {
        self.confirm_window = window;
        self
    }

    /// Sets the maximum number of sequenced events buffered while awaiting a reply.
    #[must_use]
    pub fn with_max_early_events(mut self, limit: NonZeroUsize) -> Self {
        self.max_early_events = limit;
        self
    }

    /// Sets the maximum encoded bytes buffered while awaiting a reply.
    #[must_use]
    pub fn with_max_early_bytes(mut self, limit: NonZeroUsize) -> Self {
        self.max_early_bytes = limit;
        self
    }

    /// Configured client identifier.
    #[must_use]
    pub fn client_id(&self) -> &ClientId {
        &self.client_id
    }

    /// Advertised capabilities and extension offers.
    #[must_use]
    pub fn offers(&self) -> &[AdvertisedCapability] {
        &self.offers
    }

    /// Confirmation and correlation window capacity.
    #[must_use]
    pub fn confirm_window(&self) -> NonZeroUsize {
        self.confirm_window
    }

    /// Maximum buffered early events racing ahead of a correlated reply.
    #[must_use]
    pub fn max_early_events(&self) -> NonZeroUsize {
        self.max_early_events
    }

    /// Maximum encoded bytes in the early-event buffer.
    #[must_use]
    pub fn max_early_bytes(&self) -> NonZeroUsize {
        self.max_early_bytes
    }
}
