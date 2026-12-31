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
