//! Bounded native request validation, independent of any provider.
#![allow(
    clippy::disallowed_types,
    reason = "ToolSpec parameters are the SDK-owned JSON schema representation"
)]

use crate::inference::mapping::request_tokens;
use norte_core::ModelRequest;
use north_inference_api::InferenceError;

/// Hard bounds on the native request this boundary accepts.
///
/// Capability checks cover the SDK's declared rules; these bounds cover the
/// work itself, independent of any provider.
pub(super) fn bounded(request: &ModelRequest) -> Result<(), InferenceError> {
    const MAX_MESSAGES: usize = 4096;
    const MAX_PARTS: usize = 65_536;
    const MAX_TOOLS: usize = 1024;
    const MAX_EXTENSIONS: usize = 64;
    const MAX_CACHE_BOUNDARIES: usize = 4096;
    const MAX_DEPTH: u8 = 64;
    const MAX_TEXT_BYTES: usize = 8 * 1024 * 1024;
    const MAX_TOOL_SCHEMA_BYTES: usize = 4 * 1024 * 1024;
    const MAX_CONTINUITY_TOKENS: usize = 256;

    if request.messages.len() > MAX_MESSAGES
        || request.tools.len() > MAX_TOOLS
        || request.extensions.len() > MAX_EXTENSIONS
        || request.cache_boundaries.len() > MAX_CACHE_BOUNDARIES
    {
        return Err(InferenceError::InvalidRequest);
    }
    let mut parts = 0_usize;
    let mut text_bytes = 0_usize;
    for message in &request.messages {
        parts = parts.saturating_add(message.parts.len());
        count_parts(
            &message.parts,
            0,
            &mut parts,
            &mut text_bytes,
            MAX_DEPTH,
            MAX_PARTS,
            MAX_TEXT_BYTES,
        )?;
    }
    if parts > MAX_PARTS || text_bytes > MAX_TEXT_BYTES {
        return Err(InferenceError::InvalidRequest);
    }
    let mut schema_budget = MAX_TOOL_SCHEMA_BYTES;
    for tool in &request.tools {
        if !json_within(&tool.parameters, &mut schema_budget, 0) {
            return Err(InferenceError::InvalidRequest);
        }
    }
    if request_tokens(request, MAX_CONTINUITY_TOKENS.saturating_add(1)).len()
        > MAX_CONTINUITY_TOKENS
    {
        return Err(InferenceError::InvalidRequest);
    }
    Ok(())
}

fn count_parts(
    parts: &[norte_core::Part],
    depth: u8,
    total: &mut usize,
    text_bytes: &mut usize,
    max_depth: u8,
    max_parts: usize,
    max_text: usize,
) -> Result<(), InferenceError> {
    if depth > max_depth {
        return Err(InferenceError::InvalidRequest);
    }
    for part in parts {
        *total = total.saturating_add(1);
        if *total > max_parts {
            return Err(InferenceError::InvalidRequest);
        }
        match part {
            norte_core::Part::Text(value) => {
                *text_bytes = text_bytes.saturating_add(value.text.len());
            }
            norte_core::Part::ToolResult(result) => {
                count_parts(
                    &result.parts,
                    depth.saturating_add(1),
                    total,
                    text_bytes,
                    max_depth,
                    max_parts,
                    max_text,
                )?;
            }
            _ => {}
        }
        if *text_bytes > max_text {
            return Err(InferenceError::InvalidRequest);
        }
    }
    Ok(())
}

/// Charges a JSON value against a byte budget without allocating a copy.
#[allow(
    clippy::disallowed_types,
    reason = "ToolSpec parameters are the SDK-owned JSON schema representation"
)]
fn json_within(value: &serde_json::Value, budget: &mut usize, depth: u8) -> bool {
    if depth > 64 {
        return false;
    }
    let cost = match value {
        serde_json::Value::Null | serde_json::Value::Bool(_) => 8,
        serde_json::Value::Number(_) => 32,
        serde_json::Value::String(text) => text.len().saturating_add(2),
        serde_json::Value::Array(items) => items.iter().fold(2_usize, |total, item| {
            total.saturating_add(json_cost(item, depth.saturating_add(1)))
        }),
        serde_json::Value::Object(fields) => fields.iter().fold(2_usize, |total, (key, item)| {
            total
                .saturating_add(key.len())
                .saturating_add(json_cost(item, depth.saturating_add(1)))
        }),
    };
    match budget.checked_sub(cost) {
        Some(remaining) => {
            *budget = remaining;
            true
        }
        None => false,
    }
}

#[allow(
    clippy::disallowed_types,
    reason = "ToolSpec parameters are the SDK-owned JSON schema representation"
)]
fn json_cost(value: &serde_json::Value, depth: u8) -> usize {
    let mut budget = usize::MAX;
    if json_within(value, &mut budget, depth) {
        usize::MAX.saturating_sub(budget)
    } else {
        usize::MAX
    }
}
