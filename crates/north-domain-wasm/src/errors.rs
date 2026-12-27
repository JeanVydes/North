//! Typed error serialization for the `wasm-bindgen` boundary.
use raep_client::{ClientError, ConnectError, NextError, SendError, ShutdownError};
use raep_web::WebError;
use wasm_bindgen::JsValue;

#[derive(serde::Serialize)]
struct ErrorPayload<'a> {
    kind: &'a str,
    message: &'a str,
}

pub(super) fn encode_error(kind: &str, message: &str) -> String {
    serde_json::to_string(&ErrorPayload { kind, message })
        .unwrap_or_else(|_| String::from("{\"kind\":\"protocol\",\"message\":\"error\"}"))
}

pub(super) fn js_error(kind: &str, message: &str) -> JsValue {
    JsValue::from_str(&encode_error(kind, message))
}

pub(super) fn web_error_kind(error: &WebError) -> &'static str {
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

pub(super) fn connect_error(error: &ConnectError<WebError>) -> JsValue {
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

pub(super) fn send_error(error: &SendError<WebError>) -> String {
    match error {
        SendError::Carrier(e) => encode_error(web_error_kind(e), &e.to_string()),
        SendError::Client(e) => encode_error("protocol", &e.to_string()),
    }
}

pub(super) fn next_error(error: &NextError<WebError>) -> String {
    match error {
        NextError::Carrier(e) => encode_error(web_error_kind(e), &e.to_string()),
        NextError::Client(ClientError::ConfirmationBackpressure) => {
            encode_error("backpressure", &error.to_string())
        }
        NextError::Client(e) => encode_error("protocol", &e.to_string()),
    }
}

pub(super) fn shutdown_error(error: &ShutdownError<WebError>) -> String {
    match error {
        ShutdownError::Carrier(e) => encode_error(web_error_kind(e), &e.to_string()),
    }
}
