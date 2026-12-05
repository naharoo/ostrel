use std::time::Duration;

use ostrel_backend::types::{Admission, CallRecordError, Made, NewCall, ValidatedCall};
use ostrel_backend::{BackendError, Result};
use ostrel_proto::identifiers::{CallId, Ts};
use redis::Value;

use crate::error::RedisBackendError;
use crate::reply::Fields;
use crate::scripts::{ScriptArgs, ScriptName};
use crate::ttl::{Ttl, TtlError, is_within_time_range};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum AdmissionError {
    #[error(transparent)]
    Record(#[from] CallRecordError),
    #[error("the deadline {deadline} of call {call_id} is beyond the backend time range")]
    DeadlineBeyondRange { call_id: CallId, deadline: Ts },
    #[error("the dispatch grace is unusable: {0}")]
    DispatchGrace(TtlError),
    #[error("call {call_id} is already admitted as another call")]
    Reused { call_id: CallId },
}

impl From<AdmissionError> for BackendError {
    fn from(error: AdmissionError) -> Self {
        match error {
            AdmissionError::Record(CallRecordError::Unsupported { feature, .. }) => {
                RedisBackendError::Unsupported { feature }.into()
            }
            AdmissionError::Record(error) => error.into(),
            AdmissionError::Reused { .. } => Self::Conflict {
                detail: error.to_string(),
            },
            AdmissionError::DeadlineBeyondRange { .. } | AdmissionError::DispatchGrace(_) => {
                Self::Invalid {
                    detail: error.to_string(),
                }
            }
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
        let validated = ValidatedCall::parse(call)?;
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
            attempt_timeout: validated.attempt_timeout,
            progress_interval: validated.progress_interval,
            stop_grace: validated.stop_grace,
            result_retention: validated.result_retention,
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
                Ok(Admission::Admitted {
                    call_id,
                    made: Made::New,
                })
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
                    Ok(Admission::Admitted {
                        call_id,
                        made: Made::Replay,
                    })
                } else {
                    Err(AdmissionError::Reused { call_id }.into())
                }
            }
            "beyond_time_range" => Err(crate::ttl::beyond_range(self.dispatch_grace, &mut reply)),
            _ => Err(reply.unknown_tag(&tag)),
        }
    }
}

#[cfg(test)]
#[path = "admission_test.rs"]
mod admission_test;
