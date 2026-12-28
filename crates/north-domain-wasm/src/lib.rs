//! Thin `wasm-bindgen` wrapper specializing `raep-client::Client` to
//! `north_domain::NorthDomain` over `raep-web::BrowserCarrier`.
//!
//! No dynamic JSON domain is introduced: every outbound request is decoded
//! into `north_domain::Request` before hitting the wire. Sequenced deliveries
//! are never confirmed before the application applies them; callers invoke
//! `confirm_processed(ack_token)` explicitly in contiguous FIFO order.
//! Zero `unsafe` and zero `tokio`.

pub mod protocol;

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
mod abort;
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
mod connect;
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
mod driver;
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
mod errors;

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
mod wasm {
    use super::connect::connect_inner;
    use super::driver::Command;
    use super::errors::js_error;
    use futures_channel::{mpsc, oneshot};
    use futures_util::SinkExt;
    use north_domain::{Envelope, FrameId, Request};
    use wasm_bindgen::prelude::*;
    use web_sys::AbortSignal;

    /// One classified frame or recovery state delivered by
    /// `NorthWasmClient::next_frame`.
    ///
    /// - `kind == "deliver"`: apply `frame_json` first, then call
    ///   `confirm_processed(ack_token)` in contiguous FIFO order.
    /// - `kind == "unsequenced"`: `frame_json` carries no confirmation token.
    /// - `kind == "gap"` / `"replay_expired"` / `"interrupted"`: recovery or
    ///   reattachment is required (`resume_from` / `next_sequence` carry decimal
    ///   `u64` strings). Duplicate, expired, and stale-generation frames are
    ///   filtered out before crossing the JS boundary.
    #[wasm_bindgen]
    pub struct ReceivedFrame {
        kind: &'static str,
        frame_json: Option<String>,
        ack_token: Option<String>,
        resume_from: Option<String>,
        next_sequence: Option<String>,
    }

    #[wasm_bindgen]
    impl ReceivedFrame {
        /// Delivery classification (`deliver`, `unsequenced`, `gap`,
        /// `replay_expired`, or `interrupted`).
        #[wasm_bindgen(getter)]
        #[must_use]
        pub fn kind(&self) -> String {
            self.kind.to_owned()
        }

        /// Serialized `north_domain::Frame` JSON payload (present for
        /// `deliver` and `unsequenced` only).
        #[wasm_bindgen(getter)]
        #[must_use]
        pub fn frame_json(&self) -> Option<String> {
            self.frame_json.clone()
        }

        /// Opaque confirmation token for sequenced `deliver` events.
        #[wasm_bindgen(getter)]
        #[must_use]
        pub fn ack_token(&self) -> Option<String> {
            self.ack_token.clone()
        }

        /// Last confirmed sequence (decimal `u64`) for `gap` or
        /// `replay_expired`.
        #[wasm_bindgen(getter)]
        #[must_use]
        pub fn resume_from(&self) -> Option<String> {
            self.resume_from.clone()
        }

        /// Next observed sequence (decimal `u64`) for `gap`.
        #[wasm_bindgen(getter)]
        #[must_use]
        pub fn next_sequence(&self) -> Option<String> {
            self.next_sequence.clone()
        }
    }

    /// Browser RAEP client specialized to `NorthDomain`.
    #[wasm_bindgen]
    pub struct NorthWasmClient {
        cmd_tx: mpsc::Sender<Command>,
        domain_name: String,
        domain_version: String,
    }

    impl NorthWasmClient {
        pub(super) fn from_parts(
            cmd_tx: mpsc::Sender<Command>,
            domain_name: String,
            domain_version: String,
        ) -> Self {
            Self {
                cmd_tx,
                domain_name,
                domain_version,
            }
        }
    }

    #[wasm_bindgen]
    impl NorthWasmClient {
        /// Opens a cookie-authenticated browser WebSocket to a North daemon and
        /// completes the RAEP `Hello`/`Negotiate`/`Welcome` handshake.
        ///
        /// Passing an `AbortSignal` cancels the in-flight connect future cleanly.
        ///
        /// # Errors
        ///
        /// Rejects with a JSON-encoded `{ kind, message }` error string on
        /// invalid URL/limits, abort, transport error, timeout, or domain mismatch.
        #[wasm_bindgen]
        pub async fn connect(
            ws_url: String,
            max_frame_bytes: Option<u32>,
            connect_timeout_ms: Option<u32>,
            signal: Option<AbortSignal>,
        ) -> Result<NorthWasmClient, JsValue> {
            connect_inner(ws_url, max_frame_bytes, connect_timeout_ms, None, signal).await
        }

        /// Opens a WebSocket with an allowlisted JSON object of upgrade headers
        /// (`cookie`, `origin`, `authorization`) for Node.js >= 22 runtimes.
        ///
        /// # Errors
        ///
        /// Rejects with a JSON-encoded `{ kind, message }` error string on
        /// invalid headers, invalid URL/limits, abort, transport error,
        /// timeout, or domain mismatch.
        #[wasm_bindgen]
        pub async fn connect_with_headers(
            ws_url: String,
            max_frame_bytes: Option<u32>,
            connect_timeout_ms: Option<u32>,
            headers_json: Option<String>,
            signal: Option<AbortSignal>,
        ) -> Result<NorthWasmClient, JsValue> {
            connect_inner(
                ws_url,
                max_frame_bytes,
                connect_timeout_ms,
                headers_json,
                signal,
            )
            .await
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

        /// Receives the next validated `north_domain::Frame` without confirming
        /// it, or `undefined` on clean close.
        ///
        /// # Errors
        ///
        /// Rejects with `{ kind, message }` on transport interruption, overflow,
        /// protocol error, or concurrent `next_frame()` calls.
        #[wasm_bindgen]
        pub async fn next_frame(&self) -> Result<Option<ReceivedFrame>, JsValue> {
            let (ack_tx, ack_rx) = oneshot::channel();
            self.cmd_tx
                .clone()
                .send(Command::Next { ack: ack_tx })
                .await
                .map_err(|_| js_error("closed", "client is closed"))?;
            let next = ack_rx
                .await
                .map_err(|_| js_error("closed", "client is closed"))?
                .map_err(|encoded| JsValue::from_str(&encoded))?;
            Ok(next.map(|payload| ReceivedFrame {
                kind: payload.kind,
                frame_json: payload.frame_json,
                ack_token: payload.ack_token,
                resume_from: payload.resume_from,
                next_sequence: payload.next_sequence,
            }))
        }

        /// Confirms that a sequenced delivery returned by `next_frame()` has
        /// been applied by the application, strictly in contiguous FIFO order.
        ///
        /// # Errors
        ///
        /// Rejects with `{ kind, message }` if the token is missing, duplicate,
        /// out of order, stale, or rejected by `raep_client::Client`.
        #[wasm_bindgen]
        pub async fn confirm_processed(&self, ack_token: String) -> Result<(), JsValue> {
            let (ack_tx, ack_rx) = oneshot::channel();
            self.cmd_tx
                .clone()
                .send(Command::Confirm {
                    token: ack_token,
                    ack: ack_tx,
                })
                .await
                .map_err(|_| js_error("closed", "client is closed"))?;
            ack_rx
                .await
                .map_err(|_| js_error("closed", "client is closed"))?
                .map_err(|encoded| JsValue::from_str(&encoded))
        }

        /// Permanently closes the connection without confirming unapplied
        /// events (safe to call while `next_frame()` is pending or repeatedly).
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
pub use wasm::{NorthWasmClient, ReceivedFrame};
