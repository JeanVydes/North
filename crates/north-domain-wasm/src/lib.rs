//! Thin `wasm-bindgen` wrapper specializing `raep-client::Client` to
//! `north_domain::NorthDomain` over `raep-web::BrowserCarrier`.
//!
//! No dynamic JSON domain is introduced: every outbound request is decoded
//! into `north_domain::Request` (enforcing `UnsupportedPresentation`,
//! `NorthResourceKind`, and typed identifiers in Rust) before hitting the wire.
//! Zero `unsafe` and zero `tokio`.

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
mod wasm {
    use north_domain::{ClientId, Domain, Envelope, FrameId, Negotiate, NorthDomain, Request};
    use raep_client::{Client, ConnectError};
    use raep_web::{BrowserCarrier, Limits, WebError};
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::Duration;
    use wasm_bindgen::prelude::*;

    #[derive(serde::Serialize)]
    struct ErrorPayload<'a> {
        kind: &'a str,
        message: &'a str,
    }

    type InnerClient = Rc<RefCell<Option<Client<NorthDomain, BrowserCarrier<NorthDomain>>>>>;

    fn js_error(kind: &str, message: &str) -> JsValue {
        let escaped = serde_json::to_string(&ErrorPayload { kind, message })
            .unwrap_or_else(|_| String::from("{\"kind\":\"protocol\",\"message\":\"error\"}"));
        JsValue::from_str(&escaped)
    }

    fn web_error_kind(error: &WebError) -> &'static str {
        match error {
            WebError::Configuration => "configuration",
            WebError::Transport => "transport",
            WebError::Deadline => "deadline",
            WebError::Capacity => "capacity",
            WebError::Protocol => "protocol",
            WebError::Interrupted => "interrupted",
            WebError::Closed => "closed",
        }
    }

    fn connect_error(error: &ConnectError<WebError>) -> JsValue {
        match error {
            ConnectError::Carrier(err) => js_error(web_error_kind(err), &err.to_string()),
            ConnectError::Negotiation => {
                js_error("negotiation", "missing or inconsistent hello/welcome")
            }
            ConnectError::Client(err) => js_error("protocol", &err.to_string()),
            ConnectError::DomainMismatch => {
                js_error("domain_mismatch", "domain vocabulary is not compatible")
            }
        }
    }

    /// Browser RAEP client specialized to `NorthDomain`.
    #[wasm_bindgen]
    pub struct NorthWasmClient {
        inner: InnerClient,
        domain_name: String,
        domain_version: String,
    }

    #[wasm_bindgen]
    impl NorthWasmClient {
        /// Opens a cookie-authenticated browser WebSocket to a North daemon and
        /// completes the RAEP `Hello`/`Negotiate`/`Welcome` handshake.
        ///
        /// # Errors
        ///
        /// Rejects with a JSON-encoded `{ kind, message }` error string on
        /// invalid URL/limits, transport error, timeout, or domain mismatch.
        #[wasm_bindgen]
        pub async fn connect(
            ws_url: String,
            max_frame_bytes: Option<u32>,
            connect_timeout_ms: Option<u32>,
        ) -> Result<NorthWasmClient, JsValue> {
            let mut limits = Limits::default();
            if let Some(bytes) = max_frame_bytes {
                limits.max_frame_bytes = usize::try_from(bytes)
                    .map_err(|_| js_error("configuration", "max_frame_bytes out of range"))?;
            }
            if let Some(ms) = connect_timeout_ms {
                limits.connect_timeout = Duration::from_millis(u64::from(ms));
            }
            let identity = NorthDomain::identity()
                .map_err(|_| js_error("configuration", "invalid NorthDomain identity"))?;
            let carrier = BrowserCarrier::<NorthDomain>::connect(ws_url, limits)
                .await
                .map_err(|err| js_error(web_error_kind(&err), &err.to_string()))?;
            let offer = Negotiate {
                client: ClientId::generate(),
                domain: identity.clone(),
                capabilities: Vec::new(),
            };
            let client = Client::connect(carrier, offer, 16)
                .await
                .map_err(|err| connect_error(&err))?;
            Ok(Self {
                inner: Rc::new(RefCell::new(Some(client))),
                domain_name: identity.name.as_str().to_owned(),
                domain_version: identity.version.as_str().to_owned(),
            })
        }

        /// Negotiated domain name (`north.domain`).
        #[wasm_bindgen(getter)]
        #[must_use]
        pub fn domain_name(&self) -> String {
            self.domain_name.clone()
        }

        /// Negotiated domain version.
        #[wasm_bindgen(getter)]
        #[must_use]
        pub fn domain_version(&self) -> String {
            self.domain_version.clone()
        }

        /// Validates a JSON request against `north_domain::Request`, sends it,
        /// and returns the generated `FrameId`.
        ///
        /// # Errors
        ///
        /// Rejects with `{ kind, message }` on invalid JSON, domain validation
        /// failure, closed client, or carrier failure.
        #[wasm_bindgen]
        pub async fn send_request(&self, request_json: String) -> Result<String, JsValue> {
            let parsed: Request = serde_json::from_str(&request_json)
                .map_err(|err| js_error("protocol", &err.to_string()))?;
            let envelope = Envelope::new(FrameId::generate(), 0, (), parsed);
            let Some(mut client) = self
                .inner
                .try_borrow_mut()
                .map_err(|_| js_error("protocol", "concurrent client access"))?
                .take()
            else {
                return Err(js_error("closed", "client is closed"));
            };
            let result = client.send(envelope).await;
            let _ = self.inner.try_borrow_mut().map(|mut slot| {
                *slot = Some(client);
            });
            let id = result.map_err(|err| match err {
                raep_client::SendError::Carrier(e) => js_error(web_error_kind(&e), &e.to_string()),
                raep_client::SendError::Client(e) => js_error("protocol", &e.to_string()),
            })?;
            Ok(id.as_str().to_owned())
        }

        /// Receives the next validated `north_domain::Frame` serialized as JSON,
        /// or `undefined` on clean close.
        ///
        /// # Errors
        ///
        /// Rejects with `{ kind, message }` on transport interruption, overflow,
        /// protocol error, or concurrent access.
        #[wasm_bindgen]
        pub async fn next_frame(&self) -> Result<Option<String>, JsValue> {
            let Some(mut client) = self
                .inner
                .try_borrow_mut()
                .map_err(|_| js_error("protocol", "concurrent client access"))?
                .take()
            else {
                return Err(js_error("closed", "client is closed"));
            };
            let outcome = client.receive().await;
            let _ = self.inner.try_borrow_mut().map(|mut slot| {
                *slot = Some(client);
            });
            let Some(processed) = outcome.map_err(|err| match err {
                raep_client::NextError::Carrier(e) => js_error(web_error_kind(&e), &e.to_string()),
                raep_client::NextError::Client(e) => js_error("protocol", &e.to_string()),
            })?
            else {
                return Ok(None);
            };
            let _ = self.inner.try_borrow_mut().map(|mut slot| {
                if let Some(c) = slot.as_mut() {
                    let _ = c.confirm_processed(&processed);
                }
            });
            let json = serde_json::to_string(&processed.frame)
                .map_err(|err| js_error("protocol", &err.to_string()))?;
            Ok(Some(json))
        }

        /// Permanently closes the connection (safe to call repeatedly).
        ///
        /// # Errors
        ///
        /// Rejects with `{ kind, message }` if shutdown fails.
        #[wasm_bindgen]
        pub async fn close(&self) -> Result<(), JsValue> {
            let taken = self
                .inner
                .try_borrow_mut()
                .map_err(|_| js_error("protocol", "concurrent client access"))?
                .take();
            let Some(mut client) = taken else {
                return Ok(());
            };
            client.shutdown().await.map_err(|err| match err {
                raep_client::ShutdownError::Carrier(e) => {
                    js_error(web_error_kind(&e), &e.to_string())
                }
            })
        }
    }
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
pub use wasm::NorthWasmClient;
