use std::time::Duration;

use ostrel_backend::types::{Admission, NewCall};
use ostrel_backend::{BackendError, Result};
use ostrel_proto::identifiers::{CallId, OpId, Ts};
use ostrel_proto::ostrel::Dispatch;
use ostrel_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_proto::ostrel::internal::v1::PolicySnapshot;
use redis::Value;

use crate::error::{RedisBackendError, UnsupportedFeature};
use crate::reply::Fields;
use crate::scripts::{ScriptArgs, ScriptName};
use crate::ttl::{Ttl, TtlError, is_within_time_range};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum AdmissionError {
    #[error("the record of call {call_id} names call {named:?}")]
    OtherCall { call_id: CallId, named: String },
    #[error("the record of call {call_id} names op {named:?}, not {op}")]
    OtherOp {
        call_id: CallId,
        op: OpId,
        named: String,
    },
    #[error("the record of call {call_id} names revision 0")]
    RevisionZero { call_id: CallId },
    #[error("the record of call {call_id} has no known exchange pattern: {value}")]
    UnknownExchangePattern { call_id: CallId, value: i32 },
    #[error("the record of call {call_id} has no policy snapshot")]
    NoPolicy { call_id: CallId },
    #[error("the policy snapshot of call {call_id} has no known dispatch: {value}")]
    UnknownDispatch { call_id: CallId, value: i32 },
    #[error("the policy snapshot of call {call_id} has a zero attempt timeout")]
    ZeroAttemptTimeout { call_id: CallId },
    #[error("the policy snapshot of call {call_id} has a zero progress interval")]
    ZeroProgressInterval { call_id: CallId },
    #[error("the deadline {deadline} of call {call_id} is beyond the backend time range")]
    DeadlineBeyondRange { call_id: CallId, deadline: Ts },
    #[error("the dispatch grace is unusable: {0}")]
    DispatchGrace(TtlError),
    #[error("call {call_id} needs {feature}, which the Redis backend does not support yet")]
    Unsupported {
        call_id: CallId,
        feature: UnsupportedFeature,
    },
    #[error("call {call_id} is already admitted as another call")]
    Reused { call_id: CallId },
}

impl From<AdmissionError> for BackendError {
    fn from(error: AdmissionError) -> Self {
        match error {
            AdmissionError::Unsupported { feature, .. } => {
                RedisBackendError::Unsupported { feature }.into()
            }
            AdmissionError::Reused { .. } => Self::Conflict {
                detail: error.to_string(),
            },
            AdmissionError::OtherCall { .. }
            | AdmissionError::OtherOp { .. }
            | AdmissionError::RevisionZero { .. }
            | AdmissionError::UnknownExchangePattern { .. }
            | AdmissionError::NoPolicy { .. }
            | AdmissionError::UnknownDispatch { .. }
            | AdmissionError::ZeroAttemptTimeout { .. }
            | AdmissionError::ZeroProgressInterval { .. }
            | AdmissionError::DeadlineBeyondRange { .. }
            | AdmissionError::DispatchGrace(_) => Self::Invalid {
                detail: error.to_string(),
            },
        }
    }
}

/// A call to admit: its record describes it, it asks for nothing the Redis Backend cannot do yet, and its
/// deadline and `Dispatch` watchdog are times scripts hold exactly.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Admitting<'c> {
    call: &'c NewCall,
    dispatch_grace: Ttl,
    attempt_timeout: Option<Duration>,
    progress_interval: Option<Duration>,
    /// How long a stopping attempt may run before it counts as gone (`housekeeping.stop_grace`); none when unset.
    stop_grace: Option<Duration>,
    /// How long the call keeps its result once completed (`result_retention`).
    result_retention: Duration,
}

impl<'c> Admitting<'c> {
    pub(crate) fn new(call: &'c NewCall) -> Result<Self, AdmissionError> {
        let call_id = call.call_id;
        let record = &call.record;
        if record.call_id != call_id.to_string() {
            return Err(AdmissionError::OtherCall {
                call_id,
                named: record.call_id.clone(),
            });
        }
        if record.op_id != call.op.to_string() {
            return Err(AdmissionError::OtherOp {
                call_id,
                op: call.op.clone(),
                named: record.op_id.clone(),
            });
        }
        if record.revision == 0 {
            return Err(AdmissionError::RevisionZero { call_id });
        }
        match ExchangePattern::try_from(record.exchange_pattern) {
            Ok(ExchangePattern::Unspecified) | Err(_) => {
                return Err(AdmissionError::UnknownExchangePattern {
                    call_id,
                    value: record.exchange_pattern,
                });
            }
            Ok(_) => {}
        }
        let policy = record
            .policy
            .as_ref()
            .ok_or(AdmissionError::NoPolicy { call_id })?;
        check_supported(call, policy)?;
        let attempt_timeout = timer(policy.attempt_timeout_ms)
            .map_err(|ZeroTimer| AdmissionError::ZeroAttemptTimeout { call_id })?;
        let progress_interval = timer(policy.progress_interval_ms)
            .map_err(|ZeroTimer| AdmissionError::ZeroProgressInterval { call_id })?;
        if !is_within_time_range(call.deadline) {
            return Err(AdmissionError::DeadlineBeyondRange {
                call_id,
                deadline: call.deadline,
            });
        }
        let dispatch_grace =
            crate::ttl::ttl(call.dispatch_grace).map_err(AdmissionError::DispatchGrace)?;
        Ok(Self {
            call,
            dispatch_grace,
            attempt_timeout,
            progress_interval,
            stop_grace: Some(Duration::from_millis(record.stop_grace_ms))
                .filter(|stop_grace| !stop_grace.is_zero()),
            result_retention: Duration::from_millis(policy.result_retention_ms),
        })
    }

    /// The call, its encoded record, its deadline, and its dispatch grace, attempt timers, stop grace and result
    /// retention in microseconds, an absent timer as empty text, then the tenant, scope and client id the calls
    /// listing filters on, which scripts cannot read from the encoded record. A stop grace or retention of any length
    /// is kept: one that would end beyond the time range never ends.
    pub(crate) fn args(&self) -> ScriptArgs {
        let micros =
            |timer: Option<Duration>| timer.map_or_default(|timer| timer.as_micros().to_string());
        ScriptArgs::new()
            .text(self.call.call_id)
            .text(&self.call.op)
            .bytes(&prost::Message::encode_to_vec(&self.call.record))
            .text(self.call.deadline)
            .text(self.dispatch_grace.micros())
            .text(micros(self.attempt_timeout))
            .text(micros(self.progress_interval))
            .text(micros(self.stop_grace))
            .text(self.result_retention.as_micros())
            .text(&self.call.record.tenant)
            .text(&self.call.record.scope)
            .text(&self.call.record.client_id)
    }

    /// A call id admitted already is a replay when it was admitted with the same record, deadline and dispatch
    /// grace, and a conflict otherwise.
    pub(crate) fn outcome(&self, reply: Value) -> Result<Admission> {
        let call_id = self.call.call_id;
        let mut reply = Fields::new(ScriptName::Admit, reply)?;
        let tag = reply.text()?;
        match tag.as_str() {
            "admitted" => {
                reply.finish()?;
                Ok(Admission::Admitted { call_id })
            }
            "exists" => {
                let record = reply.call_record_init()?;
                let deadline = reply.ts()?;
                let dispatch_grace = Duration::from_micros(reply.number()?);
                reply.finish()?;
                let replayed = record == self.call.record
                    && deadline == self.call.deadline
                    && dispatch_grace == self.call.dispatch_grace;
                if replayed {
                    Ok(Admission::Admitted { call_id })
                } else {
                    Err(AdmissionError::Reused { call_id }.into())
                }
            }
            "beyond_time_range" => Err(crate::ttl::beyond_range(self.dispatch_grace, &mut reply)),
            _ => Err(reply.unknown_tag(&tag)),
        }
    }
}

fn check_supported(call: &NewCall, policy: &PolicySnapshot) -> Result<(), AdmissionError> {
    let call_id = call.call_id;
    let unsupported = |feature| AdmissionError::Unsupported { call_id, feature };
    match Dispatch::try_from(policy.dispatch) {
        Ok(Dispatch::Unicast) => {}
        Ok(Dispatch::Broadcast) => return Err(unsupported(UnsupportedFeature::Broadcast)),
        Ok(Dispatch::Unspecified) | Err(_) => {
            return Err(AdmissionError::UnknownDispatch {
                call_id,
                value: policy.dispatch,
            });
        }
    }
    if call.dedup.is_some() {
        return Err(unsupported(UnsupportedFeature::Dedup));
    }
    if !call.quotas.is_empty() {
        return Err(unsupported(UnsupportedFeature::ExactQuotas));
    }
    let limits_groups = policy
        .group_max_in_flight
        .as_ref()
        .is_some_and(|limits| limits.default_limit.is_some() || !limits.per_group.is_empty());
    if limits_groups {
        return Err(unsupported(UnsupportedFeature::GroupMaxInFlight));
    }
    Ok(())
}

struct ZeroTimer;

/// An optional policy timer in milliseconds; absent means none, and a present one must be longer than zero. A
/// timer of any length is kept: one that would end beyond the time range never comes due.
fn timer(milliseconds: Option<u64>) -> Result<Option<Duration>, ZeroTimer> {
    match milliseconds {
        None => Ok(None),
        Some(0) => Err(ZeroTimer),
        Some(milliseconds) => Ok(Some(Duration::from_millis(milliseconds))),
    }
}

#[cfg(test)]
#[path = "admission_test.rs"]
mod admission_test;
