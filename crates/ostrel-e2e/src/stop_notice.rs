//! A stop notice as the Backend publishes it on the channel of a node, for a call no node runs: a node that
//! receives it finds no attempt of that call to stop.

/// The notification payload of a stop notice of the first unicast attempt of `call_id`.
#[must_use]
pub fn payload(call_id: &str, reason: &str) -> String {
    serde_json::json!({
        "event": "CancelAttempt",
        "call_id": call_id,
        "branch": "",
        "attempt": "1",
        "reason": reason,
    })
    .to_string()
}

#[cfg(test)]
#[path = "stop_notice_test.rs"]
mod stop_notice_test;
