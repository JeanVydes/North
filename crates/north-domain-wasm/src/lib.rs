//! Thin `wasm-bindgen` wrapper specializing `raep-client::Client` to
//! `north_domain::NorthDomain` over `raep-web::BrowserCarrier`.
//!
//! No dynamic JSON domain is introduced: every outbound request is decoded
//! into `north_domain::Request` (enforcing `UnsupportedPresentation`,
//! `NorthResourceKind`, and typed identifiers in Rust) before hitting the wire.
//! A single `spawn_local` owner task drives `Client` via `receive_selectable()`,
//! so concurrent `send_request()`, `next_frame()`, and `close()` never block
//! each other or turn `close()` into a no-op. Zero `unsafe` and zero `tokio`.

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
mod errors;

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
mod wasm {
    use super::errors::{
        connect_error, encode_error, js_error, next_error, send_error, shutdown_error,
        web_error_kind,
    };
    use futures_channel::{mpsc, oneshot};
    use futures_util::{
        SinkExt, StreamExt,
        future::{Either, select},
    };
    use north_domain::{ClientId, Domain, Envelope, FrameId, Negotiate, NorthDomain, Request};
    use raep_client::{Client, NextError, Processed};
    use raep_web::{BrowserCarrier, Limits};
    use std::time::Duration;
    use wasm_bindgen::prelude::*;

    const COMMAND_QUEUE_CAPACITY: usize = 16;

    type WireClient = Client<NorthDomain, BrowserCarrier<NorthDomain>>;
    type WireResult<T> = Result<T, String>;

    enum Command {
        Send {
            envelope: Box<Envelope<Request>>,
            ack: oneshot::Sender<WireResult<String>>,
        },
        Next {
            ack: oneshot::Sender<WireResult<Option<String>>>,
        },
        Close {
            ack: oneshot::Sender<WireResult<()>>,
        },
    }

    fn answer_next(
        client: &mut WireClient,
        waiter: oneshot::Sender<WireResult<Option<String>>>,
        outcome: Result<Option<Processed<NorthDomain>>, NextError<raep_web::WebError>>,
    ) -> bool {
        match outcome {
            Ok(Some(processed)) => match serde_json::to_string(&processed.frame) {
                Ok(json) => {
                    // Confirm only after serialization succeeds so a local encode
                    // failure never advances the protocol cursor.
                    let _ = client.confirm_processed(&processed);
                    let _ = waiter.send(Ok(Some(json)));
                    true
                }
                Err(err) => {
                    let _ = waiter.send(Err(encode_error("protocol", &err.to_string())));
                    false
                }
            },
            Ok(None) => {
                let _ = waiter.send(Ok(None));
                false
            }
            Err(err) => {
                let _ = waiter.send(Err(next_error(&err)));
                false
            }
        }
    }

    async fn handle_command(
        client: &mut WireClient,
        pending_next: &mut Option<oneshot::Sender<WireResult<Option<String>>>>,
        cmd: Option<Command>,
    ) -> bool {
        match cmd {
            Some(Command::Send { envelope, ack }) => {
                let reply = client
                    .send(*envelope)
                    .await
                    .map(|id| id.as_str().to_owned())
                    .map_err(|err| send_error(&err));
                let _ = ack.send(reply);
                true
            }
            Some(Command::Next { ack }) => {
                if pending_next.is_some() {
                    let _ = ack.send(Err(encode_error("protocol", "concurrent next_frame call")));
                } else {
                    *pending_next = Some(ack);
                }
                true
            }
            Some(Command::Close { ack }) => {
                if let Some(waiter) = pending_next.take() {
                    let _ = waiter.send(Ok(None));
                }
                let reply = client.shutdown().await.map_err(|err| shutdown_error(&err));
                let _ = ack.send(reply);
                false
            }
            None => {
                if let Some(waiter) = pending_next.take() {
                    let _ = waiter.send(Ok(None));
                }
                let _ = client.shutdown().await;
                false
            }
        }
    }

    async fn drive_client(mut client: WireClient, mut cmd_rx: mpsc::Receiver<Command>) {
        let mut pending_next: Option<oneshot::Sender<WireResult<Option<String>>>> = None;
        let mut open = true;
        while open {
            if pending_next.is_some() {
                // `BrowserCarrier` implements `CancelSafeRead`, so dropping the
                // pending `receive_selectable()` future to serve a `Send` or
                // `Close` never loses or reorders buffered frames.
                let next_outcome = {
                    let read = std::pin::pin!(client.receive_selectable());
                    let cmd = std::pin::pin!(cmd_rx.next());
                    match select(read, cmd).await {
                        Either::Left((outcome, _)) => Ok(outcome),
                        Either::Right((command, _)) => Err(command),
                    }
                };
                match next_outcome {
                    Ok(outcome) => {
                        if let Some(waiter) = pending_next.take() {
                            open = answer_next(&mut client, waiter, outcome);
                        }
                    }
                    Err(command) => {
                        open = handle_command(&mut client, &mut pending_next, command).await;
                    }
                }
            } else {
                open = handle_command(&mut client, &mut pending_next, cmd_rx.next().await).await;
            }
        }
    }

    /// Browser RAEP client specialized to `NorthDomain`.
    #[wasm_bindgen]
    pub struct NorthWasmClient {
        cmd_tx: mpsc::Sender<Command>,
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
            let (cmd_tx, cmd_rx) = mpsc::channel(COMMAND_QUEUE_CAPACITY);
            wasm_bindgen_futures::spawn_local(drive_client(client, cmd_rx));
            Ok(Self {
                cmd_tx,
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
        /// and returns the generated `FrameId`. Safe to call while
        /// `next_frame()` is awaiting incoming frames.
        ///
        /// # Errors
        ///
        /// Rejects with `{ kind, message }` on invalid JSON, domain validation
        /// failure, closed client, or carrier failure.
        #[wasm_bindgen]
        pub async fn send_request(&self, request_json: String) -> Result<String, JsValue> {
            let parsed: Request = serde_json::from_str(&request_json)
                .map_err(|err| js_error("protocol", &err.to_string()))?;
            let envelope = Box::new(Envelope::new(FrameId::generate(), 0, (), parsed));
            let (ack_tx, ack_rx) = oneshot::channel();
            self.cmd_tx
                .clone()
                .send(Command::Send {
                    envelope,
                    ack: ack_tx,
                })
                .await
                .map_err(|_| js_error("closed", "client is closed"))?;
            ack_rx
                .await
                .map_err(|_| js_error("closed", "client is closed"))?
                .map_err(|encoded| JsValue::from_str(&encoded))
        }

        /// Receives the next validated `north_domain::Frame` serialized as JSON,
        /// or `undefined` on clean close.
        ///
        /// # Errors
        ///
        /// Rejects with `{ kind, message }` on transport interruption, overflow,
        /// protocol error, or concurrent `next_frame()` calls.
        #[wasm_bindgen]
        pub async fn next_frame(&self) -> Result<Option<String>, JsValue> {
            let (ack_tx, ack_rx) = oneshot::channel();
            self.cmd_tx
                .clone()
                .send(Command::Next { ack: ack_tx })
                .await
                .map_err(|_| js_error("closed", "client is closed"))?;
            ack_rx
                .await
                .map_err(|_| js_error("closed", "client is closed"))?
                .map_err(|encoded| JsValue::from_str(&encoded))
        }

        /// Permanently closes the connection (safe to call while `next_frame()`
        /// is pending and safe to call repeatedly).
        ///
        /// # Errors
        ///
        /// Rejects with `{ kind, message }` if shutdown fails.
        #[wasm_bindgen]
        pub async fn close(&self) -> Result<(), JsValue> {
            let (ack_tx, ack_rx) = oneshot::channel();
            if self
                .cmd_tx
                .clone()
                .send(Command::Close { ack: ack_tx })
                .await
                .is_err()
            {
                return Ok(());
            }
            match ack_rx.await {
                Ok(result) => result.map_err(|encoded| JsValue::from_str(&encoded)),
                Err(_) => Ok(()),
            }
        }
    }
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
pub use wasm::NorthWasmClient;
