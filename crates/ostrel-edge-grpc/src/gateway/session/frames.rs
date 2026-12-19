//! The server frames of a Session: what a node tells a responder about its Session, its registrations and
//! its attempts.

use std::time::SystemTime;

use ostrel_core::responders::{
    AttemptState, LeaseState, RegisterRefused, Registered, ResponderInstance, ResultAck,
    SessionTerms,
};
use ostrel_core::sdk_support::SdkSupport;
use ostrel_gateway_proto::identifiers::{AttemptRef, RegId};
use ostrel_gateway_proto::ostrel::gateway::v1 as wire;
use ostrel_gateway_proto::ostrel::gateway::v1::session_server_frame::Frame;
use ostrel_values::NodeId;
use prost_types::Timestamp;

use crate::gateway::frames::{DRAINING, timestamp, wire_duration};

/// The optional features of the Gateway protocol this release serves on a Session. A responder uses one only
/// where its own `Hello` listed it too.
const CAPABILITIES: [&str; 4] = [DRAIN_ACK, "progress", "resume", "streams"];

/// The capability of a Session whose node answers a `Drain` with `Drained`.
pub const DRAIN_ACK: &str = "drain_ack";

/// What a node tells a responder about the Session it just opened, with the attempts of a resume that have
/// already ended.
pub fn welcome(
    instance: &ResponderInstance,
    node_id: NodeId,
    terms: SessionTerms,
    sdk: SdkSupport,
    gone: &[AttemptRef],
) -> wire::SessionServerFrame {
    frame(Frame::Welcome(wire::Welcome {
        session_id: instance.session_id.to_string(),
        node_id: node_id.to_string(),
        capabilities: CAPABILITIES.iter().map(|&name| name.to_owned()).collect(),
        lease_ttl: Some(wire_duration(terms.lease_ttl)),
        heartbeat_interval: Some(wire_duration(terms.heartbeat_interval)),
        token_expires_at: Some(Timestamp::from(instance.token.expires_at())),
        sdk_status: sdk_status(sdk).into(),
        gone: gone.iter().map(wire_attempt).collect(),
    }))
}

/// A registration the node holds, answered with the reference the responder's own `Register` chose.
pub fn registered(reg_ref: String, registration: &Registered) -> wire::SessionServerFrame {
    frame(Frame::Registered(wire::Registered {
        reg_ref,
        reg_id: registration.reg_id.to_string(),
        lease_expires_at: Some(timestamp(registration.lease_expires_at)),
    }))
}

/// A registration the node refused, with the reason and the violations the core decided.
pub fn register_failed(reg_ref: String, refused: &RegisterRefused) -> wire::SessionServerFrame {
    frame(Frame::RegisterFailed(wire::RegisterFailed {
        reg_ref,
        reason: refused.reason().into(),
        violations: refused.violations(),
    }))
}

/// What one heartbeat renewed: the lease of every registration the Session holds and the state of every
/// attempt it reported in flight.
pub fn heartbeat_ack(
    registrations: &[(RegId, LeaseState)],
    attempts: &[(AttemptRef, AttemptState)],
) -> wire::SessionServerFrame {
    frame(Frame::HeartbeatAck(wire::HeartbeatAck {
        registrations: registrations
            .iter()
            .map(|&(reg_id, lease)| reg_state(reg_id, lease))
            .collect(),
        attempts: attempts
            .iter()
            .map(|(attempt, state)| attempt_state(attempt, state))
            .collect(),
    }))
}

/// The stop of an attempt, which the responder's handler is told at once.
pub fn cancel_invocation(attempt: &AttemptRef, reason: &str) -> wire::SessionServerFrame {
    frame(Frame::Cancel(wire::CancelInvocation {
        r#ref: Some(wire_attempt(attempt)),
        reason: reason.to_owned(),
    }))
}

/// The end of an attempt's stream, which the responder's handler stops sending on: the outcome the call ends
/// with, read from the reason the attempt was stopped for.
pub fn stream_end(attempt: &AttemptRef, reason: &str) -> wire::SessionServerFrame {
    let (code, detail_code) = match reason {
        "IDLE_TIMEOUT" => (wire::OutcomeCode::DeadlineExceeded, "IDLE_TIMEOUT"),
        "STREAM_INTERRUPTED" => (wire::OutcomeCode::StreamInterrupted, ""),
        "DEADLINE" => (wire::OutcomeCode::DeadlineExceeded, ""),
        "CALLER_DETACHED" => (wire::OutcomeCode::Cancelled, "CALLER_DETACHED"),
        "REJECTED" => (wire::OutcomeCode::Rejected, ""),
        "RESPONDER_FAILED" => (wire::OutcomeCode::ResponderFailed, ""),
        _caller_cancel => (wire::OutcomeCode::Cancelled, ""),
    };
    frame(Frame::StreamEnd(wire::StreamEnd {
        r#ref: Some(wire_attempt(attempt)),
        outcome: Some(wire::Outcome {
            code: code.into(),
            detail_code: detail_code.to_owned(),
            call_id: attempt.call_id.to_string(),
            ..wire::Outcome::default()
        }),
    }))
}

pub fn result_ack(attempt: &AttemptRef, ack: ResultAck) -> wire::SessionServerFrame {
    frame(Frame::ResultAck(wire::ResultAck {
        r#ref: Some(wire_attempt(attempt)),
        accepted: ack.accepted,
        retry: ack.retry,
    }))
}

pub fn reauth_ok(expires_at: SystemTime) -> wire::SessionServerFrame {
    frame(Frame::ReauthOk(wire::ReAuthOk {
        expires_at: Some(Timestamp::from(expires_at)),
    }))
}

/// Why a node lets a Session go: it is draining, and the responder serves on from another node. It names no
/// wait, because another node is ready now.
pub fn go_away() -> wire::SessionServerFrame {
    frame(Frame::GoAway(wire::GoAway {
        reason: DRAINING.to_owned(),
        reconnect_after: None,
    }))
}

/// The answer to a `Drain`: every invocation the node claimed for the Session has been sent, and none follows.
pub fn drained() -> wire::SessionServerFrame {
    frame(Frame::Drained(wire::Drained {}))
}

/// The attempt a frame names.
pub fn wire_attempt(attempt: &AttemptRef) -> wire::AttemptRef {
    wire::AttemptRef {
        call_id: attempt.call_id.to_string(),
        branch: attempt.branch.to_string(),
        attempt: attempt.attempt.get(),
    }
}

/// How this release treats the SDK of a Session. An SDK it no longer serves refuses the Session before its
/// `Hello` is read, and one this node cannot read is a release no window was applied to.
fn sdk_status(sdk: SdkSupport) -> wire::SdkStatus {
    match sdk {
        SdkSupport::Supported => wire::SdkStatus::Supported,
        SdkSupport::Deprecated => wire::SdkStatus::Deprecated,
        SdkSupport::Unsupported | SdkSupport::Unknown => wire::SdkStatus::Unspecified,
    }
}

fn reg_state(reg_id: RegId, lease: LeaseState) -> wire::RegState {
    match lease {
        LeaseState::Ok { expires_at } => wire::RegState {
            reg_id: reg_id.to_string(),
            live: true,
            lease_expires_at: Some(timestamp(expires_at)),
        },
        LeaseState::Gone => wire::RegState {
            reg_id: reg_id.to_string(),
            live: false,
            lease_expires_at: None,
        },
    }
}

fn attempt_state(attempt: &AttemptRef, state: &AttemptState) -> wire::AttemptState {
    let (state, cancel_reason) = match state {
        AttemptState::Running => (wire::attempt_state::State::Running, String::new()),
        AttemptState::CancelRequested { reason } => {
            (wire::attempt_state::State::CancelRequested, reason.clone())
        }
        AttemptState::Gone => (wire::attempt_state::State::Gone, String::new()),
    };
    wire::AttemptState {
        r#ref: Some(wire_attempt(attempt)),
        state: state.into(),
        cancel_reason,
    }
}

/// An item the caller sent the Responder of `attempt`.
pub fn stream_item(attempt: &AttemptRef, seq: u64, payload: Vec<u8>) -> wire::SessionServerFrame {
    frame(Frame::Item(wire::SessionItem {
        r#ref: Some(wire_attempt(attempt)),
        seq,
        payload,
    }))
}

/// The caller of `attempt` closed what it sends, which ended at `seq`.
pub fn stream_half_close(attempt: &AttemptRef, seq: u64) -> wire::SessionServerFrame {
    frame(Frame::HalfClose(wire::SessionHalfClose {
        r#ref: Some(wire_attempt(attempt)),
        seq,
    }))
}

/// The credits the caller of `attempt` granted on the items its Responder sends.
pub fn stream_credits(attempt: &AttemptRef, items: u32, bytes: u64) -> wire::SessionServerFrame {
    frame(Frame::StreamCredits(wire::SessionCredits {
        r#ref: Some(wire_attempt(attempt)),
        items,
        bytes,
    }))
}

fn frame(frame: Frame) -> wire::SessionServerFrame {
    wire::SessionServerFrame { frame: Some(frame) }
}

#[cfg(test)]
#[path = "frames_test.rs"]
mod frames_test;
