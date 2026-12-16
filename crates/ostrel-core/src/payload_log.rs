//! The payloads of a call as a DEBUG log line shows them, for an op whose effective policy sets
//! `log_payloads`: its request, its response, a declared error and the first item of each direction of a stream. The plaintext is taken where a caller of this module hands over the bytes: no decryption
//! happens before it yet, and the one seam where it would is the argument `bytes` of [`rendered`].

use prost_reflect::{DynamicMessage, MessageDescriptor, SerializeOptions};
use tracing::Level;

use crate::call_log::CallLogContext;

/// The most bytes of a payload a line shows.
pub(crate) const MAX_LOGGED_BYTES: usize = 4 * 1024;

/// The most bytes of a payload on the wire that are decoded and rendered for a line: a larger one is shown as
/// its size alone.
pub(crate) const MAX_RENDERED_WIRE_BYTES: usize = 64 * 1024;

/// What a payload line is about, which names its message.
#[derive(Debug, Clone, Copy)]
pub(crate) enum PayloadLine {
    Request,
    Response,
    DeclaredError,
    FirstRequestItem,
    FirstResponseItem,
}

/// Writes one DEBUG line with the payload `render` shows, in the context of its call. `render` is called only
/// when the line is written, so a node that does not log at DEBUG decodes nothing.
pub(crate) fn log_payload(
    context: &CallLogContext,
    line: PayloadLine,
    size: usize,
    render: impl FnOnce() -> String,
) {
    context.span().in_scope(|| {
        if !tracing::enabled!(Level::DEBUG) {
            return;
        }
        let json = render();
        match line {
            PayloadLine::Request => {
                tracing::debug!(%json, bytes = size, "the request payload of a call");
            }
            PayloadLine::Response => {
                tracing::debug!(%json, bytes = size, "the response payload of a call");
            }
            PayloadLine::DeclaredError => {
                tracing::debug!(%json, bytes = size, "the declared error payload of a call");
            }
            PayloadLine::FirstRequestItem => {
                tracing::debug!(%json, bytes = size, "the first item of the request stream of a call");
            }
            PayloadLine::FirstResponseItem => {
                tracing::debug!(%json, bytes = size, "the first item of the response stream of a call");
            }
        }
    });
}

/// The JSON of the message `bytes` encodes, cut to [`MAX_LOGGED_BYTES`]; bytes that are not that message are
/// shown as their size and never as themselves, and bytes beyond [`MAX_RENDERED_WIRE_BYTES`] as their size alone.
pub(crate) fn rendered(message: &MessageDescriptor, bytes: &[u8]) -> String {
    if bytes.len() > MAX_RENDERED_WIRE_BYTES {
        return too_large(bytes.len());
    }
    match DynamicMessage::decode(message.clone(), bytes) {
        Ok(decoded) => shown(&decoded, bytes.len()),
        Err(_undecodable) => format!("[a payload of {} bytes that does not decode]", bytes.len()),
    }
}

/// The JSON of `message`, which was `wire_bytes` long on the wire, as a line shows it: the whole text up to
/// [`MAX_LOGGED_BYTES`], else its first bytes and a mark with the size of the payload. The writer stops the
/// serialisation at the cut, so a message that renders to far more than it weighs costs no more than the cut.
pub(crate) fn shown(message: &DynamicMessage, wire_bytes: usize) -> String {
    shown_counting(message, wire_bytes).0
}

/// [`shown`], with how many bytes of JSON were offered to the writer to get there.
fn shown_counting(message: &DynamicMessage, wire_bytes: usize) -> (String, usize) {
    if wire_bytes > MAX_RENDERED_WIRE_BYTES {
        return (too_large(wire_bytes), 0);
    }
    let mut kept = CutWriter::default();
    let mut serializer = serde_json::Serializer::new(&mut kept);
    let options = SerializeOptions::new().skip_default_fields(false);
    let written = message.serialize_with_options(&mut serializer, &options);
    let offered = kept.offered;
    let text = match (written, kept.cut) {
        (_, true) => format!(
            "{}… [cut: {wire_bytes} bytes of protobuf]",
            kept.text_up_to_a_character()
        ),
        (Ok(()), false) => kept.text_up_to_a_character(),
        (Err(_unserialisable), false) => {
            format!("[a payload of {wire_bytes} bytes that does not decode]")
        }
    };
    (text, offered)
}

fn too_large(wire_bytes: usize) -> String {
    format!("[a payload of {wire_bytes} bytes, too large to show]")
}

/// Takes the first [`MAX_LOGGED_BYTES`] bytes written to it, and refuses the write that goes past them, which
/// stops the serialisation that writes into it.
#[derive(Default)]
struct CutWriter {
    kept: Vec<u8>,
    offered: usize,
    cut: bool,
}

impl CutWriter {
    /// The kept bytes as text, ended on a character boundary.
    fn text_up_to_a_character(&self) -> String {
        match std::str::from_utf8(&self.kept) {
            Ok(text) => text.to_owned(),
            Err(error) => {
                String::from_utf8_lossy(self.kept.get(..error.valid_up_to()).unwrap_or_default())
                    .into_owned()
            }
        }
    }
}

impl std::io::Write for CutWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.offered += bytes.len();
        let room = MAX_LOGGED_BYTES - self.kept.len();
        if bytes.len() <= room {
            self.kept.extend_from_slice(bytes);
            return Ok(bytes.len());
        }
        self.kept
            .extend_from_slice(bytes.get(..room).unwrap_or_default());
        self.cut = true;
        Err(std::io::Error::other("the text passed its cut"))
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
#[path = "payload_log_test.rs"]
mod payload_log_test;
