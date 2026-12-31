use std::time::Duration;

use ostrel_backend::types::{
    Admission, CallRecordError, Made, NewCall, OpClosureRefusal, QuotaTerms, ValidatedCall,
    is_sampled, sampled_trace_id,
};
use ostrel_backend::{BackendError, Result};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::Dispatch;
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use redis::Value;

use crate::dedup::{DedupClaim, DedupWindow, hash, record_state};
use crate::quotas::{push_args, throttled};
use crate::reply::Fields;
use crate::scripts::{ScriptArgs, ScriptName};
use crate::ttl::{Ttl, TtlError};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum AdmissionError {
    #[error(transparent)]
    Record(#[from] CallRecordError),
    #[error("the timeout of the call is unusable: {0}")]
    Timeout(TtlError),
    #[error("the dispatch grace is unusable: {0}")]
    DispatchGrace(TtlError),
    #[error("call {call_id} is already admitted as another call")]
    Reused { call_id: CallId },
    #[error(transparent)]
    DedupWindow(#[from] DedupWindow),
}

impl From<AdmissionError> for BackendError {
    fn from(error: AdmissionError) -> Self {
        match error {
            AdmissionError::Record(error) => error.into(),
            AdmissionError::Reused { .. } => Self::Conflict {
                detail: error.to_string(),
            },
            AdmissionError::DedupWindow(window) => window.into(),
            AdmissionError::Timeout(_) | AdmissionError::DispatchGrace(_) => Self::Invalid {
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
    timeout: Ttl,
    dispatch_grace: Ttl,
    attempt_timeout: Option<Duration>,
    progress_interval: Option<Duration>,
    /// How long a stopping attempt may run before it counts as gone (`housekeeping.stop_grace`); none when unset.
    stop_grace: Option<Duration>,
    /// How long the call keeps its result once completed (`result_retention`).
    result_retention: Duration,
    /// The Dedup Record the call claims, if any.
    dedup: Option<DedupClaim>,
    /// The quotas the call is checked against.
    quotas: Vec<QuotaTerms>,
    /// The group limits the call keeps for the claims that look them up, as `admit` is told of them.
    group_limits: String,
    /// Whether the call goes to one group or to every group.
    dispatch: Dispatch,
    /// The exchange pattern the call's record names, which every move of the call reports.
    exchange_pattern: ExchangePattern,
    /// How long the call's streams may go without an item, as its policy says; none for no limit.
    stream_idle_timeout: Option<Duration>,
    /// The policy snapshot's call timeout in milliseconds and whether it encrypts payloads, which a call's status
    /// reads without the encoded record.
    timeout_ms: u64,
    encrypt_payloads: bool,
}

impl<'c> Admitting<'c> {
    pub(crate) fn new(call: &'c NewCall) -> Result<Self, AdmissionError> {
        let call_id = call.call_id;
        let validated = ValidatedCall::parse(call)?;
        let policy = call
            .record
            .policy
            .as_ref()
            .ok_or(CallRecordError::NoPolicy { call_id })?;
        let timeout = crate::ttl::ttl(call.timeout).map_err(AdmissionError::Timeout)?;
        let dispatch_grace =
            crate::ttl::ttl(call.dispatch_grace).map_err(AdmissionError::DispatchGrace)?;
        let dedup = call
            .dedup
            .zip(validated.dedup)
            .map(|(spec, terms)| DedupClaim::of(&call.op, &spec, terms));
        Ok(Self {
            call,
            timeout,
            dispatch_grace,
            attempt_timeout: validated.attempt_timeout,
            progress_interval: validated.progress_interval,
            stop_grace: validated.stop_grace,
            result_retention: validated.result_retention,
            dedup,
            quotas: validated.quotas,
            group_limits: crate::group_limits::encode(&validated.group_limits),
            dispatch: validated.dispatch,
            exchange_pattern: validated.exchange_pattern,
            stream_idle_timeout: validated.stream_idle_timeout,
            timeout_ms: policy.timeout_ms,
            encrypt_payloads: policy.encrypt_payloads,
        })
    }

    /// The call, its encoded record, its timeout, and its dispatch grace, attempt timers, stop grace and result
    /// retention in microseconds, an absent timer as empty text, then the tenant, scope and client id the calls
    /// listing filters on, which scripts cannot read from the encoded record. A stop grace or retention of any length
    /// is kept: one that would end beyond the time range never ends.
    pub(crate) fn args(&self) -> ScriptArgs {
        self.base_args()
    }

    /// The arguments of the step that admits as `mode` says, which the script reads last.
    pub(crate) fn args_in(&self, mode: &str) -> ScriptArgs {
        self.base_args().text(mode)
    }

    fn base_args(&self) -> ScriptArgs {
        let micros =
            |timer: Option<Duration>| timer.map_or_default(|timer| timer.as_micros().to_string());
        let args = ScriptArgs::new()
            .text(self.call.call_id)
            .text(&self.call.op)
            .bytes(&prost::Message::encode_to_vec(&self.call.record))
            .text(self.timeout.micros())
            .text(self.dispatch_grace.micros())
            .text(micros(self.attempt_timeout))
            .text(micros(self.progress_interval))
            .text(micros(self.stop_grace))
            .text(self.result_retention.as_micros())
            .text(&self.call.record.tenant)
            .text(&self.call.record.scope)
            .text(&self.call.record.client_id);
        let args = match &self.dedup {
            Some(claim) => claim.push_args(args),
            None => DedupClaim::none_args(args),
        };
        let dispatch = if self.dispatch == Dispatch::Broadcast {
            "BROADCAST"
        } else {
            ""
        };
        push_args(
            &self.quotas,
            args.text(&self.group_limits)
                .text(dispatch)
                .text(i32::from(self.exchange_pattern))
                .text(self.call.span_id)
                .text(micros(self.stream_idle_timeout))
                .text(&self.call.record.caller_node),
        )
        .bytes(
            self.call
                .forwarded_token
                .as_ref()
                .map_or(&[][..], |token| token.expose().as_ref()),
        )
        .text(u8::from(is_sampled(self.call.record.trace.as_ref())))
        .text(sampled_trace_id(self.call.record.trace.as_ref()).unwrap_or_default())
        .text(self.timeout_ms)
        .text(u8::from(self.encrypt_payloads))
    }

    /// A call id admitted already, or answered already, is a replay when it was sent with the same record,
    /// deadline, dispatch grace and claim, and a conflict otherwise.
    pub(crate) fn outcome(&self, reply: Value) -> Result<Admission> {
        let call_id = self.call.call_id;
        let mut reply = Fields::new(ScriptName::Admit, reply)?;
        let tag = reply.text()?;
        match tag.as_str() {
            "admitted" => {
                let admitted_at = reply.ts()?;
                let deadline = reply.ts()?;
                reply.finish()?;
                Ok(Admission::Admitted {
                    call_id,
                    made: Made::New,
                    admitted_at,
                    deadline,
                })
            }
            "exists" => {
                let sent = self.sent(&mut reply)?;
                let claim = reply.text()?;
                let request_hash = reply.text()?;
                let admitted_at = reply.ts()?;
                let deadline = reply.ts()?;
                reply.finish()?;
                let claimed = self.dedup.as_ref().map_or(("", String::new()), |claim| {
                    (claim.record(), claim.request_hash_text())
                });
                if sent && claim == claimed.0 && request_hash == claimed.1 {
                    Ok(Admission::Admitted {
                        call_id,
                        made: Made::Replay,
                        admitted_at,
                        deadline,
                    })
                } else {
                    Err(AdmissionError::Reused { call_id }.into())
                }
            }
            "op_closed" => {
                let op = self.call.op.clone();
                let state = reply.text()?;
                reply.finish()?;
                Err(match state.as_str() {
                    "lapsed" => OpClosureRefusal::Lapsed { op },
                    _ => OpClosureRefusal::Closed { op },
                }
                .into_error())
            }
            "attached" => {
                let original = reply.parse()?;
                let record_state = record_state(&mut reply)?;
                reply.finish()?;
                Ok(Admission::Attached {
                    call_id: original,
                    record_state,
                    made: Made::New,
                })
            }
            "conflict" => {
                let original = reply.parse()?;
                reply.finish()?;
                Ok(Admission::Conflict {
                    call_id: original,
                    made: Made::New,
                })
            }
            "answered" => self.answered(reply),
            "throttled" => {
                let throttled = throttled(&mut reply)?;
                reply.finish()?;
                Ok(throttled)
            }
            "dedup_window_beyond_time_range" => {
                let from = reply.ts()?;
                Err(DedupWindow { call_id, from }.into())
            }
            "beyond_time_range" => Err(crate::ttl::beyond_range(self.dispatch_grace, &mut reply)),
            "timeout_beyond_time_range" => Err(crate::ttl::beyond_range(self.timeout, &mut reply)),
            _ => Err(reply.unknown_tag(&tag)),
        }
    }

    /// Reads the answer an attach or a conflict got when it was sent before, which is a replay if this is the
    /// same request.
    fn answered(&self, mut reply: Fields) -> Result<Admission> {
        let call_id = self.call.call_id;
        let kind = reply.text()?;
        let original = reply.parse()?;
        let admission = match kind.as_str() {
            "attached" => Admission::Attached {
                call_id: original,
                record_state: record_state(&mut reply)?,
                made: Made::Replay,
            },
            "conflict" => {
                let _state = reply.text()?;
                let _cached = reply.text()?;
                Admission::Conflict {
                    call_id: original,
                    made: Made::Replay,
                }
            }
            _ => return Err(reply.unexpected_word("attached or conflict", &kind)),
        };
        let sent = self.sent(&mut reply)?;
        let request_hash = hash(&mut reply)?;
        reply.finish()?;
        let same_request = self
            .call
            .dedup
            .is_some_and(|spec| spec.request_hash == request_hash);
        if sent && same_request {
            Ok(admission)
        } else {
            Err(AdmissionError::Reused { call_id }.into())
        }
    }

    /// Reads the record, timeout and dispatch grace a call id was sent with before, and whether they are this
    /// call's.
    fn sent(&self, reply: &mut Fields) -> Result<bool> {
        let record = reply.call_record_init()?;
        let timeout = Duration::from_micros(reply.number()?);
        let dispatch_grace = Duration::from_micros(reply.number()?);
        Ok(record == self.call.record
            && timeout == self.call.timeout
            && dispatch_grace == self.call.dispatch_grace)
    }
}

#[cfg(test)]
#[path = "admission_test.rs"]
mod admission_test;
