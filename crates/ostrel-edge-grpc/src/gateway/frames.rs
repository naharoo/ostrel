//! The server frames of a call stream, and the wire form of the instants and durations they carry.

use std::time::Duration;

use ostrel_core::admission::AdmittedCall;
use ostrel_core::attachments::{Attachment, Finished};
use ostrel_proto::detail_code::PAYLOAD_TOO_LARGE;
use ostrel_proto::ostrel::gateway::v1::{
    Accepted, BranchResult, Credits, Final, InvokeServerFrame, Item, Keepalive, Moved, Outcome,
    OutcomeCode, Progress, invoke_server_frame::Frame,
};

pub use ostrel_core::wire_time::{timestamp, wire_duration};

/// Why a node moves a call stream: it is draining, and the call goes on elsewhere.
pub const DRAINING: &str = "DRAINING";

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
///
/// The branches of a Broadcast answer in one frame, each bounded by `caps.max_response_bytes` and together by
/// nothing, so a frame that would pass `largest`, the largest message of the listener, is not sent: the call ends
/// `RESPONDER_FAILED/PAYLOAD_TOO_LARGE`, with the outcome of each of its branches and no payload, instead of the
/// transport failing the stream with no word of how the call ended.
pub fn finished_frame(finished: Finished, largest: usize) -> InvokeServerFrame {
    let whole = frame(Frame::Final(Final {
        outcome: Some(finished.outcome.clone()),
        payload: finished.response.to_vec(),
        branches: finished.branches.clone(),
    }));
    if finished.branches.is_empty() || prost::Message::encoded_len(&whole) <= largest {
        return whole;
    }
    let outcome = Outcome {
        code: OutcomeCode::ResponderFailed.into(),
        executed: finished.outcome.executed,
        detail:
            "the answers of the branches together do not fit the largest message of the listener"
                .to_owned(),
        detail_code: PAYLOAD_TOO_LARGE.to_owned(),
        attempts: finished.outcome.attempts,
        call_id: finished.outcome.call_id,
        ..Outcome::default()
    };
    frame(Frame::Final(Final {
        outcome: Some(outcome),
        payload: Vec::new(),
        branches: finished
            .branches
            .into_iter()
            .map(|branch| BranchResult {
                payload: Vec::new(),
                ..branch
            })
            .collect(),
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

fn frame(frame: Frame) -> InvokeServerFrame {
    InvokeServerFrame { frame: Some(frame) }
}

#[cfg(test)]
#[path = "frames_test.rs"]
mod frames_test;
