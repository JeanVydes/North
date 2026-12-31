//! Pure OSC 52 terminal clipboard helper with zero external dependencies.

use std::io::{self, Write};

const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn push_sextet(out: &mut String, idx: u32) {
    let i = usize::try_from(idx & 0x3f).unwrap_or(0);
    if let Some(&ch) = TABLE.get(i) {
        out.push(char::from(ch));
    }
}

/// Encodes `bytes` using standard RFC 4648 base64 without line wrapping.
#[must_use]
pub(super) fn base64_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3).saturating_mul(4));
    let (chunks, remainder) = bytes.as_chunks::<3>();
    for &[b0, b1, b2] in chunks {
        let n = (u32::from(b0) << 16) | (u32::from(b1) << 8) | u32::from(b2);
        push_sextet(&mut out, n >> 18);
        push_sextet(&mut out, n >> 12);
        push_sextet(&mut out, n >> 6);
        push_sextet(&mut out, n);
    }
    match *remainder {
        [b0] => {
            let n = u32::from(b0) << 16;
            push_sextet(&mut out, n >> 18);
            push_sextet(&mut out, n >> 12);
            out.push_str("==");
        }
        [b0, b1] => {
            let n = (u32::from(b0) << 16) | (u32::from(b1) << 8);
            push_sextet(&mut out, n >> 18);
            push_sextet(&mut out, n >> 12);
            push_sextet(&mut out, n >> 6);
            out.push('=');
        }
        _ => {}
    }
    out
}

/// Emits an OSC 52 sequence to place `text` on the terminal host clipboard.
pub(super) fn copy_osc52(writer: &mut impl Write, text: &str) -> io::Result<()> {
    let encoded = base64_encode(text.as_bytes());
    write!(writer, "\x1b]52;c;{encoded}\x07")?;
    writer.flush()
}

/// Content retrieved from the system clipboard via platform CLI tools (no extra crates).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ClipboardRead {
    /// Raw image bytes captured from clipboard (`name` carries synthetic extension).
    Image { name: String, data: Vec<u8> },
    /// Plain UTF-8 text captured from clipboard.
    Text(String),
    /// No clipboard helper succeeded or clipboard was empty.
    Unavailable,
}

/// Reads an image or text payload from the system clipboard (`wl-paste`, `xclip`, or `pbpaste`).
#[must_use]
pub(super) fn read_system_clipboard() -> ClipboardRead {
    use std::process::{Command, Stdio};

    for (mime, ext) in [
        ("image/png", "png"),
        ("image/jpeg", "jpg"),
        ("image/webp", "webp"),
        ("image/gif", "gif"),
    ] {
        if let Ok(out) = Command::new("wl-paste")
            .args(["--no-newline", "--type", mime])
            .stderr(Stdio::null())
            .output()
            && out.status.success()
            && !out.stdout.is_empty()
        {
            return ClipboardRead::Image {
                name: format!("clipboard-image.{ext}"),
                data: out.stdout,
            };
        }
        if let Ok(out) = Command::new("xclip")
            .args(["-selection", "clipboard", "-t", mime, "-o"])
            .stderr(Stdio::null())
            .output()
            && out.status.success()
            && !out.stdout.is_empty()
        {
            return ClipboardRead::Image {
                name: format!("clipboard-image.{ext}"),
                data: out.stdout,
            };
        }
    }
    for (prog, args) in [
        ("wl-paste", &["--no-newline"][..]),
        ("xclip", &["-selection", "clipboard", "-o"][..]),
        ("pbpaste", &[][..]),
    ] {
        if let Ok(out) = Command::new(prog).args(args).stderr(Stdio::null()).output()
            && out.status.success()
            && !out.stdout.is_empty()
            && let Ok(text) = String::from_utf8(out.stdout)
        {
            return ClipboardRead::Text(text);
        }
    }
    ClipboardRead::Unavailable
}

/// Applies a system clipboard read onto `state`, staging images as inline chips.
pub(super) fn apply_system_clipboard(state: &mut crate::repl::state::ReplState) {
    use crate::repl::precedence::resolve_selection;
    use crate::repl::state::stage_attachment_bytes;

    match read_system_clipboard() {
        ClipboardRead::Image { name, data } => {
            let active_binding = state
                .catalog
                .as_ref()
                .and_then(|c| resolve_selection(&state.layers, c).ok())
                .map(|eff| eff.binding);
            match stage_attachment_bytes(
                &name,
                data,
                state.draft.attachments().len(),
                active_binding.as_ref(),
            ) {
                Ok(item) => {
                    let msg = format!(
                        "attached {} ({}, {} B)",
                        item.display_name(),
                        item.mime,
                        item.bytes
                    );
                    state.composer_insert_attachment(item);
                    state.set_toast(msg);
                }
                Err(err) => state.set_toast(err.to_string()),
            }
        }
        ClipboardRead::Text(text) => {
            let _ = crate::repl::input::handle_paste(state, &text);
        }
        ClipboardRead::Unavailable => {
            state.set_toast("system clipboard unavailable (use terminal paste)");
        }
    }
}
