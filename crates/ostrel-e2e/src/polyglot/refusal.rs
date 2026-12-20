//! The message a node gave when it refused, read out of the failure the Rust SDK reports.
//!
//! A fixture prints what the node said and not what its own SDK wrapped it in, so that the four languages of
//! the matrix print the same line for the same refusal (ADR 1043). This is the Rust side of that: the node's
//! message travels inside a typed failure, at the end of a chain of sources.

use std::error::Error;
use std::fmt;

use ostrel_sdk::{CallError, ServeError, StreamBroken};

/// The message the node refused with, where `failure` is a refusal of this node at all.
pub fn node_refusal(failure: &(dyn Error + 'static)) -> Option<String> {
    let mut link = Some(failure);
    while let Some(failed) = link {
        if let Some(ServeError::Refused { message, .. }) = failed.downcast_ref::<ServeError>() {
            return Some(message.clone());
        }
        if let Some(StreamBroken::Rpc { message, .. }) = failed.downcast_ref::<StreamBroken>() {
            return Some(message.clone());
        }
        link = failed.source();
    }
    None
}

/// What a fixture says about a failure: the node's own message where the node refused it, and everything the
/// failure says otherwise.
pub fn said_of(failure: &(dyn Error + 'static)) -> String {
    node_refusal(failure).unwrap_or_else(|| chain_of(failure))
}

/// What a fixture says of a call that did not complete. A node refuses a call by its outcome and not by a
/// status of the transport, so the message is the detail the outcome carries, where it carries one.
pub fn said_of_call<E: fmt::Debug>(failure: &CallError<E>) -> String {
    match failure {
        CallError::Ostrel(outcome) => said_by_the_node(outcome.detail(), &Debugged(failure)),
        CallError::App(_declared) => format!("{failure:?}"),
    }
}

/// The message the node gave, where it gave one; everything the failure says otherwise.
pub fn said_by_the_node(detail: &str, otherwise: &dyn fmt::Display) -> String {
    if detail.is_empty() {
        return otherwise.to_string();
    }
    detail.to_owned()
}

/// A failure said in full, as a fixture says one the node gave no message for.
struct Debugged<'a, T: fmt::Debug>(&'a T);

impl<T: fmt::Debug> fmt::Display for Debugged<'_, T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:?}", self.0)
    }
}

fn chain_of(failure: &(dyn Error + 'static)) -> String {
    let mut said = failure.to_string();
    let mut link = failure.source();
    while let Some(caused) = link {
        said.push_str(": ");
        said.push_str(&caused.to_string());
        link = caused.source();
    }
    said
}

#[cfg(test)]
#[path = "refusal_test.rs"]
mod refusal_test;
