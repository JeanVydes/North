//! Bounded single-document output for authorized CLI projections.
use serde::Serialize;
use std::io::{self, Write};

pub(super) const LIMIT: usize = 4 * 1024 * 1024;

/// A size or codec failure emits nothing. OS errors during the final write
/// can still produce partial output, so consumers must check the exit status.
pub(super) fn write(report: &impl Serialize, mut output: impl Write) -> io::Result<()> {
    let mut buffer = Buffer(Vec::new());
    report
        .serialize(&mut serde_json::Serializer::with_formatter(
            &mut buffer,
            Printable,
        ))
        .map_err(io::Error::other)?;
    buffer.write_all(b"\n")?;
    output.write_all(&buffer.0)?;
    output.flush()
}

struct Buffer(Vec<u8>);

impl Write for Buffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self
            .0
            .len()
            .checked_add(bytes.len())
            .is_none_or(|size| size > LIMIT)
        {
            return Err(io::Error::new(
                io::ErrorKind::FileTooLarge,
                "discovery output exceeded limit",
            ));
        }
        self.0.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Serde escapes quotes, backslashes and C0. Escape all remaining non-printable
/// and non-ASCII text as JSON UTF-16 units, including DEL, C1 and bidi controls.
struct Printable;

impl serde_json::ser::Formatter for Printable {
    fn write_string_fragment<W: Write + ?Sized>(
        &mut self,
        writer: &mut W,
        fragment: &str,
    ) -> io::Result<()> {
        for unit in fragment.encode_utf16() {
            match u8::try_from(unit) {
                Ok(byte @ b' '..=b'~') => writer.write_all(&[byte])?,
                _ => write!(writer, r"\u{unit:04x}")?,
            }
        }
        Ok(())
    }
}
