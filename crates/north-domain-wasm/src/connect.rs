//! Shared `connect` helper for browser cookie and Node header handshakes.
use super::abort::{AbortRaceError, race_abort};
use super::driver::{CONFIRM_WINDOW, drive_client};
use super::errors::{connect_error, js_error, web_error_kind};
use super::wasm::NorthWasmClient;
use futures_channel::mpsc;
use north_domain::{ClientId, Domain, Negotiate, NorthDomain};
use raep_client::Client;
use raep_web::{BrowserCarrier, Limits};
use std::{collections::BTreeMap, time::Duration};
use wasm_bindgen::prelude::*;
use web_sys::AbortSignal;

const COMMAND_QUEUE_CAPACITY: usize = 16;

fn parse_headers(raw: Option<String>) -> Result<Vec<(String, String)>, JsValue> {
    let Some(raw) = raw else {
        return Ok(Vec::new());
    };
    let map: BTreeMap<String, String> = serde_json::from_str(&raw)
        .map_err(|_| js_error("configuration", "headers_json must be a string map"))?;
    Ok(map.into_iter().collect())
}

pub(super) async fn connect_inner(
    ws_url: String,
    max_frame_bytes: Option<u32>,
    connect_timeout_ms: Option<u32>,
    headers_json: Option<String>,
    signal: Option<AbortSignal>,
) -> Result<NorthWasmClient, JsValue> {
    let mut limits = Limits::default();
    if let Some(bytes) = max_frame_bytes {
        limits.max_frame_bytes = usize::try_from(bytes)
            .map_err(|_| js_error("configuration", "max_frame_bytes out of range"))?;
    }
    if let Some(ms) = connect_timeout_ms {
        limits.connect_timeout = Duration::from_millis(u64::from(ms));
    }
    let headers = parse_headers(headers_json)?;
    let identity = NorthDomain::identity()
        .map_err(|_| js_error("configuration", "invalid NorthDomain identity"))?;
    let connect_fut = async {
        let carrier = if headers.is_empty() {
            BrowserCarrier::<NorthDomain>::connect(ws_url, limits).await
        } else {
            BrowserCarrier::<NorthDomain>::connect_with_headers(ws_url, limits, headers).await
        }
        .map_err(|err| js_error(web_error_kind(&err), &err.to_string()))?;
        let offer = Negotiate {
            client: ClientId::generate(),
            domain: identity.clone(),
            capabilities: Vec::new(),
        };
        Client::connect(carrier, offer, CONFIRM_WINDOW)
            .await
            .map_err(|err| connect_error(&err))
    };
    let client = match race_abort(signal, connect_fut).await {
        Ok(result) => result?,
        Err(AbortRaceError::Aborted) => {
            return Err(js_error("interrupted", "connection aborted"));
        }
        Err(AbortRaceError::Listener(msg)) => return Err(js_error("protocol", &msg)),
    };
    let (cmd_tx, cmd_rx) = mpsc::channel(COMMAND_QUEUE_CAPACITY);
    wasm_bindgen_futures::spawn_local(drive_client(client, cmd_rx));
    Ok(NorthWasmClient::from_parts(
        cmd_tx,
        identity.name.as_str().to_owned(),
        identity.version.as_str().to_owned(),
    ))
}
