//! What a caller fixture must have printed: the script of each exchange, and the comparison that refuses
//! anything else.

use crate::polyglot::exchange::{
    ANNOUNCED, CHATTED, Exchange, ORDER_ID, SENT_ITEMS, WATCHED_ITEMS,
};
use crate::polyglot::language::Language;

/// The line a caller prints when a stream of answers ended.
const END: &str = "end";

/// What precedes the message of the node on the line a caller prints when the node refused its call.
pub const FAILED_PREFIX: &str = "failed: ";

/// The transcript of a caller the node refused: the message the node gave, and nothing else (ADR 1043).
pub fn refused(message: &str) -> Vec<String> {
    vec![format!("{FAILED_PREFIX}{message}")]
}

/// What a caller fixture printed, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transcript(Vec<String>);

impl Transcript {
    pub fn of(lines: Vec<String>) -> Self {
        Self(lines)
    }

    pub fn lines(&self) -> &[String] {
        &self.0
    }
}

/// What the caller of `exchange` prints when `responder` answered it, with one branch per group of `groups`
/// where the exchange is a Broadcast.
pub fn scripted(exchange: Exchange, responder: Language, groups: &[String]) -> Vec<String> {
    let sdk = responder.sdk_name();
    match exchange {
        Exchange::RequestResponse => vec![format!("response {ORDER_ID}@{sdk}")],
        Exchange::RequestStream => (0..WATCHED_ITEMS)
            .map(|index| format!("item {sdk} {index}"))
            .chain([END.to_owned()])
            .collect(),
        Exchange::StreamRequest => vec![format!("digest {SENT_ITEMS}")],
        Exchange::Channel => CHATTED
            .iter()
            .map(|status| format!("item {sdk} {}", status.to_uppercase()))
            .chain([END.to_owned()])
            .collect(),
        Exchange::Broadcast => {
            let mut sorted: Vec<&String> = groups.iter().collect();
            sorted.sort();
            sorted
                .into_iter()
                .map(|group| format!("branch {group} {}", ANNOUNCED + 1))
                .chain([END.to_owned()])
                .collect()
        }
    }
}

/// What a caller printed where it is not what the exchange scripts.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the {exchange} caller printed {seen:?}, not {expected:?}")]
pub struct Mismatch {
    pub exchange: Exchange,
    pub expected: Vec<String>,
    pub seen: Vec<String>,
}

/// That `seen` is what the caller of `exchange` prints when `responder` answered it.
pub fn check(
    exchange: Exchange,
    responder: Language,
    groups: &[String],
    seen: &Transcript,
) -> Result<(), Mismatch> {
    check_against(exchange, scripted(exchange, responder, groups), seen)
}

/// That `seen` is `expected`, where what the caller of `exchange` prints is not what an exchange scripts: the
/// refusal of a release that no longer serves the caller's SDK.
pub fn check_against(
    exchange: Exchange,
    expected: Vec<String>,
    seen: &Transcript,
) -> Result<(), Mismatch> {
    if seen.lines() == expected {
        return Ok(());
    }
    Err(Mismatch {
        exchange,
        expected,
        seen: seen.lines().to_vec(),
    })
}

#[cfg(test)]
#[path = "expectations_test.rs"]
mod expectations_test;
