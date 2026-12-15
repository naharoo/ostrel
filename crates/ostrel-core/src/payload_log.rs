//! The payloads of a call as a DEBUG log line shows them, for an op whose effective policy sets
//! `log_payloads`. The plaintext is taken where a caller of this module hands over the bytes: no decryption
//! happens before it yet, and the one seam where it would is the argument `bytes` of [`rendered`].

use prost_reflect::{DynamicMessage, MessageDescriptor};
use tracing::Level;

use crate::call_log::CallLogContext;
use crate::json_transcoding::protobuf_to_json;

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
        }
    });
}

/// The JSON of the message `bytes` encodes, cut to [`MAX_LOGGED_BYTES`]; bytes that are not that message are
/// shown as their size and never as themselves.
pub(crate) fn rendered(message: &MessageDescriptor, bytes: &[u8]) -> String {
    match protobuf_to_json(message, bytes) {
        Ok(json) => cut(&String::from_utf8_lossy(&json)),
        Err(_undecodable) => format!("[a payload of {} bytes that does not decode]", bytes.len()),
    }
}

/// What rendering a message showed, and how many bytes of JSON it took to get there.
pub(crate) struct Shown {
    pub(crate) text: String,
    pub(crate) offered: usize,
}

pub(crate) fn shown(message: &DynamicMessage, wire_bytes: usize) -> Shown {
    let _ = wire_bytes;
    let mut writer = serde_json::Serializer::new(Vec::new());
    let options = prost_reflect::SerializeOptions::new().skip_default_fields(false);
    let _ = message.serialize_with_options(&mut writer, &options);
    let json = writer.into_inner();
    Shown {
        offered: json.len(),
        text: cut(&String::from_utf8_lossy(&json)),
    }
}

/// `text` as it is, or its first [`MAX_LOGGED_BYTES`] bytes, ended on a character boundary, with a mark that
/// says how long it was.
fn cut(text: &str) -> String {
    if text.len() <= MAX_LOGGED_BYTES {
        return text.to_owned();
    }
    let end = (0..=MAX_LOGGED_BYTES)
        .rev()
        .find(|&at| text.is_char_boundary(at))
        .unwrap_or(0);
    format!(
        "{}… [cut: {} bytes in all]",
        text.get(..end).unwrap_or_default(),
        text.len()
    )
}

#[cfg(test)]
#[path = "payload_log_test.rs"]
mod payload_log_test;
