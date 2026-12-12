//! The server frames of a call stream, and the wire form of the instants and durations they carry.

use std::time::Duration;

use ostrel_core::admission::AdmittedCall;
use ostrel_core::attachments::{Attachment, Finished};
use ostrel_core::node_clock::system_time;
use ostrel_proto::identifiers::Ts;
use ostrel_proto::ostrel::gateway::v1::{
    Accepted, BranchResult, Credits, Final, InvokeServerFrame, Item, Keepalive, Moved, Outcome,
    Progress, invoke_server_frame::Frame,
};
use prost_types::Timestamp;

/// Why a node moves a call stream: it is draining, and the call goes on elsewhere.
pub const DRAINING: &str = "DRAINING";

/// The longest duration the wire holds. A timeout beyond it outlasts every call, which is what a caller
/// reading the saturated value learns too.
const LONGEST_DURATION: prost_types::Duration = prost_types::Duration {
    seconds: i64::MAX,
    nanos: 999_999_999,
};

/// The first frame of a call this node admitted, with the policy the admission decided and the interval at
/// which this node keeps a call stream alive.
pub fn accepted(admitted: &AdmittedCall, keepalive_interval: Duration) -> InvokeServerFrame {
    frame(Frame::Accepted(Accepted {
        call_id: admitted.call_id.to_string(),
        attached: admitted.attached,
        deprecated: admitted.deprecated,
        revision: admitted.revision,
        deadline: Some(timestamp(admitted.deadline)),
        effective_timeout: Some(wire_duration(admitted.effective_timeout)),
        effective_max_attempts: admitted.effective_max_attempts,
        effective_wait_for_responder: Some(wire_duration(admitted.effective_wait_for_responder)),
        keepalive_interval: Some(wire_duration(keepalive_interval)),
        up_credits: admitted
            .up_window
            .map_or(0, |window| u32::try_from(window.items).unwrap_or(u32::MAX)),
        up_credit_bytes: admitted.up_window.map_or(0, |window| window.bytes),
    }))
}

/// The first frame of an attachment to a call that is already running: it joined an existing call, and the
/// deadline is the attachment's own. The call's policy is the one its own `Accepted` carried.
pub fn attached(attachment: &Attachment, keepalive_interval: Duration) -> InvokeServerFrame {
    frame(Frame::Accepted(Accepted {
        call_id: attachment.call_id().to_string(),
        attached: true,
        deadline: Some(timestamp(attachment.deadline())),
        keepalive_interval: Some(wire_duration(keepalive_interval)),
        ..Accepted::default()
    }))
}

/// The last frame of a call stream: how the call ended, with the response of a winning result.
pub fn final_outcome(outcome: Outcome, response: &[u8]) -> InvokeServerFrame {
    frame(Frame::Final(Final {
        outcome: Some(outcome),
        payload: response.to_vec(),
        branches: Vec::new(),
    }))
}

/// The last frame of a call that finished: its outcome, its response and the branches of a Broadcast.
pub fn finished_frame(finished: Finished) -> InvokeServerFrame {
    frame(Frame::Final(Final {
        outcome: Some(finished.outcome),
        payload: finished.response.to_vec(),
        branches: finished.branches,
    }))
}

/// A frame for a branch of a Broadcast that ended while the call goes on.
pub fn branch_frame(result: BranchResult) -> InvokeServerFrame {
    frame(Frame::Branch(result))
}

/// A frame for the latest progress report of the call.
pub fn progress_frame(report: Progress) -> InvokeServerFrame {
    frame(Frame::Progress(report))
}

pub fn moved() -> InvokeServerFrame {
    frame(Frame::Moved(Moved {
        reason: DRAINING.to_owned(),
    }))
}

/// An item the Responder sent the caller.
pub fn item_frame(seq: u64, payload: Vec<u8>) -> InvokeServerFrame {
    frame(Frame::Item(Item { seq, payload }))
}

/// The credits the Responder granted the caller, on the items the caller sends.
pub fn credits_frame(items: u32, bytes: u64) -> InvokeServerFrame {
    frame(Frame::Credits(Credits { items, bytes }))
}

pub fn keepalive() -> InvokeServerFrame {
    frame(Frame::Keepalive(Keepalive {}))
}

/// The wire form of a Backend instant.
pub fn timestamp(instant: Ts) -> Timestamp {
    Timestamp::from(system_time(instant))
}

/// The wire form of a duration, saturated at the longest the wire holds.
pub fn wire_duration(duration: Duration) -> prost_types::Duration {
    prost_types::Duration::try_from(duration).unwrap_or(LONGEST_DURATION)
}

fn frame(frame: Frame) -> InvokeServerFrame {
    InvokeServerFrame { frame: Some(frame) }
}

#[cfg(test)]
#[path = "frames_test.rs"]
mod frames_test;
