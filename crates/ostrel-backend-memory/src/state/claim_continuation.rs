//! The continuation of a claim as the memory Backend writes it: the registration it was handed out for, and the
//! position each queue was left at, as text the next claim of the registration passes back.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::str::FromStr;

use ostrel_backend::types::ClaimContinuation;
use ostrel_gateway_proto::identifiers::{GroupName, OpId, RegId};

use super::queues::{Place, Position, Positions};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{text:?} is not a continuation handed out by a claim of registration {reg_id}")]
pub(crate) struct ContinuationError {
    text: String,
    reg_id: RegId,
}

impl ContinuationError {
    pub(crate) fn refused(continuation: &ClaimContinuation, reg_id: &RegId) -> Self {
        Self {
            text: continuation.to_string(),
            reg_id: *reg_id,
        }
    }
}

/// The continuation that says where the claim of `reg_id` left the queues in `positions`.
#[expect(
    clippy::expect_used,
    reason = "the text of a continuation always starts with a registration id, which is never empty"
)]
pub(crate) fn encode(reg_id: &RegId, positions: &Positions) -> ClaimContinuation {
    let mut text = reg_id.to_string();
    for ((op, place), position) in &positions.0 {
        let place = match place {
            Place::Group(group) => format!("g{}", hex(group.as_str())),
            Place::Unassigned => "u".to_owned(),
        };
        let position = match position {
            Position::After(order) => order.to_string(),
            Position::Ended => "e".to_owned(),
        };
        write!(text, ";{},{place},{position}", hex(&op.to_string()))
            .expect("writing to a string does not fail");
    }
    ClaimContinuation::try_from(text).expect("a continuation starts with a registration id")
}

/// The positions a continuation handed out for `reg_id` holds; a continuation that is none of these, or that
/// was handed out for another registration, is refused.
pub(crate) fn decode(
    continuation: &ClaimContinuation,
    reg_id: &RegId,
) -> Result<Positions, ContinuationError> {
    let refused = || ContinuationError::refused(continuation, reg_id);
    let mut parts = continuation.as_str().split(';');
    if parts.next() != Some(reg_id.to_string().as_str()) {
        return Err(refused());
    }
    let mut positions = BTreeMap::new();
    for part in parts {
        let [op, place, position] = part.split(',').collect::<Vec<_>>()[..] else {
            return Err(refused());
        };
        let op = unhex(op)
            .and_then(|text| OpId::from_str(&text).ok())
            .ok_or_else(refused)?;
        let place = match place.strip_prefix('g') {
            Some(group) => unhex(group)
                .and_then(|text| GroupName::from_str(&text).ok())
                .map(Place::Group),
            None => (place == "u").then_some(Place::Unassigned),
        }
        .ok_or_else(refused)?;
        let position = match position {
            "e" => Some(Position::Ended),
            order => order.parse().ok().map(Position::After),
        }
        .ok_or_else(refused)?;
        if positions.insert((op, place), position).is_some() {
            return Err(refused());
        }
    }
    Ok(Positions(positions))
}

fn hex(text: &str) -> String {
    text.bytes().fold(String::new(), |mut hex, byte| {
        let _written = write!(hex, "{byte:02x}");
        hex
    })
}

fn unhex(hex: &str) -> Option<String> {
    if hex.is_empty() || !hex.len().is_multiple_of(2) || !hex.is_ascii() {
        return None;
    }
    let bytes: Option<Vec<u8>> = (0..hex.len())
        .step_by(2)
        .map(|at| {
            hex.get(at..at + 2)
                .and_then(|pair| u8::from_str_radix(pair, 16).ok())
        })
        .collect();
    String::from_utf8(bytes?).ok()
}

#[cfg(test)]
#[path = "claim_continuation_test.rs"]
mod claim_continuation_test;
