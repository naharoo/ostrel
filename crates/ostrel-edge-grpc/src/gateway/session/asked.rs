//! What a client frame of an open Session asks the node for.

use ostrel_core::responders::{
    AttemptHeartbeat, ProgressReport, RegistrationRequest, ReportId, ReportedResult,
};
use ostrel_gateway_proto::identifiers::{AttemptNumber, AttemptRef, Branch, CallId, RegId};
use ostrel_gateway_proto::ostrel::gateway::v1 as wire;
use ostrel_gateway_proto::ostrel::gateway::v1::session_client_frame::Frame;
use tonic::Status;

use crate::gateway::session::hello::registration;
use crate::gateway::status::{AttemptRefError, ProtocolViolation};

/// What one client frame of an open Session asks for.
#[derive(Debug, PartialEq, Eq)]
pub enum Asked {
    Register {
        /// The correlation id the responder's own frame chose, which its answer carries back.
        reg_ref: String,
        request: RegistrationRequest,
    },
    Deregister(RegId),
    Grant {
        reg_id: RegId,
        credits: u32,
    },
    /// The attempts a heartbeat reports in flight, with the progress their handlers reported.
    Heartbeat(Vec<AttemptHeartbeat>),
    Reported {
        attempt: AttemptRef,
        result: ReportedResult,
    },
    ReAuth(String),
    /// An item the responder sends the caller of `attempt`, numbered `seq`.
    StreamItem {
        attempt: AttemptRef,
        seq: u64,
        payload: Vec<u8>,
    },
    /// The end of the items the responder sends the caller of `attempt`, numbered `seq`.
    StreamHalfClose {
        attempt: AttemptRef,
        seq: u64,
    },
    /// The credits the responder grants the caller of `attempt` for the items it sends.
    StreamCredits {
        attempt: AttemptRef,
        items: u32,
        bytes: u64,
    },
    /// The responder is shutting down and takes no further invocation.
    Drain,
}

/// Why a client frame of an open Session was not carried out.
#[derive(Debug, PartialEq, Eq)]
pub enum NotAsked {
    Violated(ProtocolViolation),
}

impl NotAsked {
    pub fn status(&self) -> Status {
        match self {
            Self::Violated(violation) => violation.status(),
        }
    }
}

impl From<ProtocolViolation> for NotAsked {
    fn from(violation: ProtocolViolation) -> Self {
        Self::Violated(violation)
    }
}

pub fn asked_of(
    frame: wire::SessionClientFrame,
    draw_report_id: &dyn Fn() -> ReportId,
) -> Result<Asked, NotAsked> {
    match frame.frame {
        Some(Frame::Register(register)) => Ok(Asked::Register {
            reg_ref: register.reg_ref.clone(),
            request: registration(register),
        }),
        Some(Frame::Deregister(deregister)) => Ok(Asked::Deregister(reg_id(&deregister.reg_id)?)),
        Some(Frame::Grant(grant)) => Ok(Asked::Grant {
            reg_id: reg_id(&grant.reg_id)?,
            credits: grant.n,
        }),
        Some(Frame::Heartbeat(heartbeat)) => Ok(Asked::Heartbeat(
            heartbeat
                .in_flight
                .iter()
                .map(|attempt| reported_attempt(attempt, draw_report_id))
                .collect::<Result<_, _>>()?,
        )),
        Some(Frame::Result(reported)) => result(reported),
        Some(Frame::Reauth(reauth)) => Ok(Asked::ReAuth(reauth.access_token)),
        Some(Frame::Drain(_)) => Ok(Asked::Drain),
        Some(Frame::Item(item)) => Ok(Asked::StreamItem {
            attempt: named_attempt(item.r#ref.as_ref())?,
            seq: item.seq,
            payload: item.payload,
        }),
        Some(Frame::StreamCredits(credits)) => Ok(Asked::StreamCredits {
            attempt: named_attempt(credits.r#ref.as_ref())?,
            items: credits.items,
            bytes: credits.bytes,
        }),
        Some(Frame::HalfClose(half_close)) => Ok(Asked::StreamHalfClose {
            attempt: named_attempt(half_close.r#ref.as_ref())?,
            seq: half_close.seq,
        }),
        Some(Frame::Hello(_)) => Err(ProtocolViolation::SecondHello.into()),
        None => Err(ProtocolViolation::NoSessionFrame.into()),
    }
}

/// The attempt a frame names.
pub fn attempt_ref(named: &wire::AttemptRef) -> Result<AttemptRef, ProtocolViolation> {
    let attempt = AttemptRef {
        call_id: named
            .call_id
            .parse::<CallId>()
            .map_err(AttemptRefError::NotACallId)?,
        branch: named
            .branch
            .parse::<Branch>()
            .map_err(AttemptRefError::NotABranch)?,
        attempt: AttemptNumber::try_from(named.attempt)
            .map_err(AttemptRefError::NotAnAttemptNumber)?,
    };
    Ok(attempt)
}

fn reg_id(named: &str) -> Result<RegId, ProtocolViolation> {
    named.parse().map_err(ProtocolViolation::NotARegistration)
}

fn reported_attempt(
    heartbeat: &wire::AttemptHeartbeat,
    draw_report_id: &dyn Fn() -> ReportId,
) -> Result<AttemptHeartbeat, ProtocolViolation> {
    let progress = heartbeat
        .progress
        .as_ref()
        .map(|progress| {
            ProgressReport::new(progress.percent, progress.message.clone(), draw_report_id())
        })
        .transpose()
        .map_err(ProtocolViolation::NotAProgressReport)?;
    Ok(AttemptHeartbeat {
        attempt: named_attempt(heartbeat.r#ref.as_ref())?,
        progress,
    })
}

fn named_attempt(named: Option<&wire::AttemptRef>) -> Result<AttemptRef, ProtocolViolation> {
    attempt_ref(named.ok_or(ProtocolViolation::NoAttempt)?)
}

fn result(reported: wire::Result) -> Result<Asked, NotAsked> {
    let attempt = named_attempt(reported.r#ref.as_ref())?;
    let result = match reported.result.ok_or(ProtocolViolation::NoResult)? {
        wire::result::Result::Payload(payload) => ReportedResult::Response(payload),
        wire::result::Result::AppError(error) => ReportedResult::AppError {
            r#type: error.r#type,
            payload: error.payload,
            retryable: error.retryable,
            message: error.message,
        },
        wire::result::Result::Failure(failure) => ReportedResult::Failure {
            detail: failure.detail,
            detail_code: failure.detail_code,
        },
        wire::result::Result::Cancelled(_) => ReportedResult::Cancelled,
    };
    Ok(Asked::Reported { attempt, result })
}

impl From<AttemptRefError> for ProtocolViolation {
    fn from(error: AttemptRefError) -> Self {
        Self::NotAnAttempt(error)
    }
}

#[cfg(test)]
#[path = "asked_test.rs"]
mod asked_test;
