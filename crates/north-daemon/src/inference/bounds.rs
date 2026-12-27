//! Bounded native request validation, independent of any provider.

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
        if !json_within(&tool.parameters, &mut schema_budget) {
            return Err(InferenceError::InvalidRequest);
        }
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

const MAX_JSON_DEPTH: usize = 64;

#[allow(
    clippy::disallowed_types,
    reason = "ToolSpec parameters are the SDK-owned JSON schema representation"
)]
enum JsonFrame<'a> {
    Array(std::slice::Iter<'a, serde_json::Value>),
    Object(serde_json::map::Values<'a>),
}

/// Iteratively checks JSON container nesting depth in `O(MAX_JSON_DEPTH)` memory.
#[allow(
    clippy::disallowed_types,
    reason = "ToolSpec parameters are the SDK-owned JSON schema representation"
)]
fn depth_exceeded_json(root: &serde_json::Value) -> bool {
    let mut stack: Vec<JsonFrame<'_>> = Vec::new();
    if !push_json_frame(root, &mut stack) {
        return true;
    }
    while let Some(frame) = stack.last_mut() {
        let next = match frame {
            JsonFrame::Array(iter) => iter.next(),
            JsonFrame::Object(iter) => iter.next(),
        };
        match next {
            Some(child) => {
                if !push_json_frame(child, &mut stack) {
                    return true;
                }
            }
            None => {
                let _ = stack.pop();
            }
        }
    }
    false
}

#[allow(
    clippy::disallowed_types,
    reason = "ToolSpec parameters are the SDK-owned JSON schema representation"
)]
fn push_json_frame<'a>(value: &'a serde_json::Value, stack: &mut Vec<JsonFrame<'a>>) -> bool {
    match value {
        serde_json::Value::Array(items) => {
            if stack.len() >= MAX_JSON_DEPTH {
                return false;
            }
            stack.push(JsonFrame::Array(items.iter()));
        }
        serde_json::Value::Object(fields) => {
            if stack.len() >= MAX_JSON_DEPTH {
                return false;
            }
            stack.push(JsonFrame::Object(fields.values()));
        }
        _ => {}
    }
    true
}

struct LimitedBudget<'a> {
    remaining: &'a mut usize,
}

impl std::io::Write for LimitedBudget<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if buf.len() > *self.remaining {
            *self.remaining = 0;
            return Err(std::io::Error::new(
                std::io::ErrorKind::WriteZero,
                "budget exceeded",
            ));
        }
        *self.remaining = self.remaining.saturating_sub(buf.len());
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Charges a JSON value against a byte budget without allocating a copy.
#[allow(
    clippy::disallowed_types,
    reason = "ToolSpec parameters are the SDK-owned JSON schema representation"
)]
fn json_within(value: &serde_json::Value, budget: &mut usize) -> bool {
    if depth_exceeded_json(value) {
        return false;
    }
    let mut out = LimitedBudget { remaining: budget };
    serde_json::to_writer(&mut out, value).is_ok()
}
