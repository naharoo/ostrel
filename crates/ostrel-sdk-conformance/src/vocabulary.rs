//! The arguments each command of the vocabulary lists, and the refusal of any other.
//!
//! A driver that ignores an argument it does not know plays a scenario written for a primitive it has never
//! implemented, and answers it `ok`. The table is what `sdks/conformance/vocabulary.md` and `PROTOCOL.md` list,
//! and a test reads those documents against it.

use std::collections::BTreeSet;

use serde_json::Value;

/// What a line carries whichever command it is.
const ENVELOPE: [&str; 3] = ["id", "cmd", "trace"];

/// The arguments a call is built from, shared by the commands that start one.
const CALL: [&str; 11] = [
    "op",
    "payload",
    "opening",
    "first_item",
    "timeout_ms",
    "key",
    "dedup",
    "user_token",
    "target_group",
    "metadata",
    "request_type",
];

fn call_and(more: &[&'static str]) -> Vec<&'static str> {
    CALL.iter().chain(more).copied().collect()
}

/// The arguments of every command that lists them, by command name.
#[must_use]
pub fn arguments_of(name: &str) -> Option<Vec<&'static str>> {
    Some(match name {
        "connect" => vec!["assertion", "client_id"],
        "advance" => vec!["ms"],
        "asleep" => vec!["wait", "count", "began"],
        "waits" => vec![],
        "jitter" => vec!["draw"],
        "call" => call_and(&[]),
        "start" | "start_broadcast" => call_and(&["handle"]),
        "attach" => vec!["call_id", "handle", "timeout_ms", "expecting"],
        "result" => vec!["handle", "progress"],
        "cancel" => vec!["handle", "reason"],
        "detach" | "next_branch" | "collect_broadcast" => vec!["handle"],
        "cancel_call" => vec!["call_id", "reason"],
        "cancel_by_key" => vec!["op", "key", "reason"],
        "status" => vec!["call_id", "with_result"],
        "attach_broadcast" => vec!["call_id", "handle"],
        "open_stream" => call_and(&["pattern", "stream"]),
        "send_item" => vec!["stream", "item"],
        "close_sender" | "drop_sender" | "next_item" | "stream_response" => vec!["stream"],
        "cancel_stream" => vec!["stream", "reason"],
        "serve" => vec![
            "as",
            "ops",
            "group",
            "capacity",
            "drain_timeout_ms",
            "labels",
            "and",
        ],
        "ready" | "shutdown" | "served" => vec!["serve"],
        "release" => vec!["gate"],
        "reports" => vec!["count"],
        "warned" => vec![],
        _ => return None,
    })
}

/// Why `command` is refused, or `None` when every argument of it is one `name` lists.
///
/// A command the table does not name is left alone: the dispatcher answers it `unknown_command`, and that answer
/// must not be pre-empted by one about its arguments.
#[must_use]
pub fn unknown_argument(name: &str, command: &Value) -> Option<String> {
    let listed = arguments_of(name)?;
    let given = command.as_object()?;
    let unknown: BTreeSet<&str> = given
        .keys()
        .map(String::as_str)
        .filter(|argument| !listed.contains(argument) && !ENVELOPE.contains(argument))
        .collect();
    if unknown.is_empty() {
        return None;
    }
    let named: Vec<String> = unknown
        .iter()
        .map(|argument| format!("`{argument}`"))
        .collect();
    Some(format!(
        "{} is not an argument of `{name}`",
        named.join(", ")
    ))
}

#[cfg(test)]
#[path = "vocabulary_test.rs"]
mod vocabulary_test;
