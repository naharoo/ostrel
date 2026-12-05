use std::fmt::Write as _;

use ostrel_backend::types::{DedupRecord, DedupRecordState, DedupSpec, DedupTerms, dedup_hash};
use ostrel_backend::{BackendError, Result};
use ostrel_proto::identifiers::OpId;
use redis::Value;

use crate::call_record::text_value;
use crate::reply::Fields;
use crate::scripts::{ScriptArgs, ScriptName};

/// A hash as the lowercase hex text scripts and key names hold it as.
pub(crate) fn hex(hash: &[u8; 32]) -> String {
    hash.iter()
        .fold(String::with_capacity(64), |mut text, byte| {
            // Writing to a String cannot fail.
            let _infallible = write!(text, "{byte:02x}");
            text
        })
}

/// The hash `text` is the lowercase hex of; none for anything else.
pub(crate) fn parse_hash(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64
        || !text
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
        return None;
    }
    let mut hash = [0_u8; 32];
    let (pairs, _whole) = text.as_bytes().as_chunks::<2>();
    for (slot, pair) in hash.iter_mut().zip(pairs) {
        let digits = std::str::from_utf8(pair).ok()?;
        *slot = u8::from_str_radix(digits, 16).ok()?;
    }
    Some(hash)
}

/// What names a Dedup Record under the key prefix: its op and the hex of the hashes of its scope and key.
pub(crate) fn record_name(op: &OpId, scope_hash: &[u8; 32], key_hash: &[u8; 32]) -> String {
    format!("{op}:{}:{}", hex(scope_hash), hex(key_hash))
}

/// What a call that claims a Dedup Record sends `admit`: the record's name, the hash of the request, and the
/// window and cache limit of the policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DedupClaim {
    record: String,
    request_hash: [u8; 32],
    window_micros: u128,
    max_cached_result_bytes: u64,
}

impl DedupClaim {
    pub(crate) fn of(op: &OpId, spec: &DedupSpec, terms: DedupTerms) -> Self {
        Self {
            record: record_name(op, &spec.scope_hash, &spec.key_hash),
            request_hash: spec.request_hash,
            window_micros: terms.window.as_micros(),
            max_cached_result_bytes: terms.max_cached_result_bytes,
        }
    }

    pub(crate) fn push_args(&self, args: ScriptArgs) -> ScriptArgs {
        args.text(&self.record)
            .text(hex(&self.request_hash))
            .text(self.window_micros)
            .text(self.max_cached_result_bytes)
    }

    /// The arguments of a call that claims nothing.
    pub(crate) fn none_args(args: ScriptArgs) -> ScriptArgs {
        args.text("").text("").text("").text("")
    }

    /// The name of the claimed record.
    pub(crate) fn record(&self) -> &str {
        &self.record
    }

    /// The hash of the request, as the text scripts store it.
    pub(crate) fn request_hash_text(&self) -> String {
        hex(&self.request_hash)
    }
}

/// A read of the Dedup Record of an op, scope and key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DedupLookup {
    record: String,
}

impl DedupLookup {
    pub(crate) fn new(op: &OpId, scope: &str, key: &str) -> Self {
        Self {
            record: record_name(op, &dedup_hash(scope), &dedup_hash(key)),
        }
    }

    pub(crate) fn args(&self) -> ScriptArgs {
        ScriptArgs::new().text(&self.record)
    }

    /// The name of the record.
    pub(crate) fn name(&self) -> &str {
        &self.record
    }

    /// Reads the `dedup_record` script's reply: `absent`, or `record, call_id, request_hash, state, cached,
    /// admitted_at, [expires_at]`.
    pub(crate) fn record(reply: Value) -> Result<Option<DedupRecord>> {
        let mut reply = Fields::new(ScriptName::DedupRecord, reply)?;
        let tag = reply.text()?;
        match tag.as_str() {
            "absent" => {
                reply.finish()?;
                Ok(None)
            }
            "record" => {
                let call_id = reply.parse()?;
                let request_hash = hash(&mut reply)?;
                let state = record_state(&mut reply)?;
                let admitted_at = reply.ts()?;
                let mut expiry = reply.nested()?;
                let expires_at = if expiry.is_empty() {
                    None
                } else {
                    Some(expiry.ts()?)
                };
                expiry.finish()?;
                reply.finish()?;
                Ok(Some(DedupRecord {
                    call_id,
                    request_hash,
                    state,
                    admitted_at,
                    expires_at,
                }))
            }
            _ => Err(reply.unknown_tag(&tag)),
        }
    }
}

/// Reads a hash from its hex.
pub(crate) fn hash(fields: &mut Fields) -> Result<[u8; 32]> {
    let text = fields.text()?;
    parse_hash(&text).ok_or_else(|| fields.unexpected("a hash in hex", &text_value(&text)))
}

/// Reads the state of a record and whether its result is cached: `IN_FLIGHT` and nothing, or `COMPLETED` and `1`
/// or `0`.
pub(crate) fn record_state(fields: &mut Fields) -> Result<DedupRecordState> {
    let state = fields.text()?;
    let cached = fields.text()?;
    match (state.as_str(), cached.as_str()) {
        ("IN_FLIGHT", "") => Ok(DedupRecordState::InFlight),
        ("COMPLETED", "1") => Ok(DedupRecordState::Completed { cached: true }),
        ("COMPLETED", "0") => Ok(DedupRecordState::Completed { cached: false }),
        _ => Err(fields.unexpected(
            "IN_FLIGHT, or COMPLETED with its cached flag",
            &text_value(&format!("{state} {cached}")),
        )),
    }
}

impl From<DedupWindow> for BackendError {
    fn from(error: DedupWindow) -> Self {
        Self::Invalid {
            detail: error.to_string(),
        }
    }
}

/// A claim whose window the Backend cannot hold the end of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the dedup window of call {call_id} from {from} ends beyond the backend time range")]
pub(crate) struct DedupWindow {
    pub(crate) call_id: ostrel_proto::identifiers::CallId,
    pub(crate) from: ostrel_proto::identifiers::Ts,
}

#[cfg(test)]
#[path = "dedup_test.rs"]
mod dedup_test;
