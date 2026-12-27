use std::fmt::Write as _;
use std::time::Duration;

use ostrel_backend::types::{
    Admission, CallRecordError, DedupRecordState, DedupSpec, Made, NewCall, QuotaTerms,
    ValidatedCall, is_sampled, sampled_trace_id,
};
use ostrel_backend::{BackendError, Result};
use ostrel_gateway_proto::identifiers::{CallId, OpId};
use ostrel_gateway_proto::ostrel::Dispatch;
use ostrel_proto::ostrel::internal::v1::CallRecordInit;
use ostrel_values::Ts;
use postgres_types::Type;
use prost::Message as _;

use crate::backend::PostgresBackend;
use crate::functions::{column, only_row, unexpected};
use crate::time::ts_from_micros;
use crate::ttl::{beyond_range, ttl_micros};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum AdmissionError {
    #[error(transparent)]
    Record(#[from] CallRecordError),
    #[error("call {call_id} is already admitted as another call")]
    Reused { call_id: CallId },
    #[error("the dedup window of call {call_id} from {from} ends beyond the backend time range")]
    DedupWindow { call_id: CallId, from: Ts },
}

impl From<AdmissionError> for BackendError {
    fn from(error: AdmissionError) -> Self {
        match error {
            AdmissionError::Record(error) => error.into(),
            AdmissionError::Reused { .. } => Self::Conflict {
                detail: error.to_string(),
            },
            AdmissionError::DedupWindow { .. } => {
                Self::Invalid {
                    detail: error.to_string(),
                }
            }
        }
    }
}

/// The text of a hash as the dedup record's name and the quota keys carry it.
pub(crate) fn hex(hash: &[u8; 32]) -> String {
    hash.iter()
        .fold(String::with_capacity(64), |mut text, byte| {
            // Writing to a String cannot fail.
            let _infallible = write!(text, "{byte:02x}");
            text
        })
}

/// The name of the Dedup Record of an op, scope and key.
pub(crate) fn record_name(op: &OpId, spec: &DedupSpec) -> String {
    name_of_hashes(op, &spec.scope_hash, &spec.key_hash)
}

/// The name of the Dedup Record of an op for the hashes of a scope and a key.
pub(crate) fn name_of_hashes(op: &OpId, scope_hash: &[u8; 32], key_hash: &[u8; 32]) -> String {
    format!("{op}:{}:{}", hex(scope_hash), hex(key_hash))
}

/// What a call's quotas look like to `admit`: kind, name, hex of the key and the two numbers a rate or a
/// concurrency limit comes down to.
#[derive(Debug, Default)]
struct QuotaColumns {
    kinds: Vec<&'static str>,
    names: Vec<String>,
    keys: Vec<String>,
    firsts: Vec<i64>,
    seconds: Vec<i64>,
}

impl QuotaColumns {
    fn of(quotas: &[QuotaTerms]) -> Self {
        let mut columns = Self::default();
        for quota in quotas {
            let (kind, first, second) = match quota {
                QuotaTerms::Rate { terms, .. } => {
                    ("rate", terms.interval_micros(), terms.tolerance_micros())
                }
                QuotaTerms::Concurrency { max_in_flight, .. } => {
                    ("slots", i64::from(max_in_flight.get()), 0)
                }
            };
            columns.kinds.push(kind);
            columns.names.push(quota.name().to_owned());
            columns.keys.push(hex(&quota.key_hash()));
            columns.firsts.push(first);
            columns.seconds.push(second);
        }
        columns
    }
}

/// A call to admit: its record describes it and its deadline and `Dispatch` watchdog are times the database holds.
pub(crate) struct Admitting<'c> {
    call: &'c NewCall,
    validated: ValidatedCall,
    timeout: i64,
    dispatch_grace: i64,
    dedup: Option<String>,
    request_hash: Option<String>,
    quotas: QuotaColumns,
    group_limit_default: Option<i64>,
    group_limit_groups: Vec<String>,
    group_limit_values: Vec<i64>,
    timeout_ms: i64,
    encrypt_payloads: bool,
}

fn micros(timer: Option<Duration>) -> Option<i64> {
    timer.map(|timer| i64::try_from(timer.as_micros()).unwrap_or(i64::MAX))
}

impl<'c> Admitting<'c> {
    pub(crate) fn new(call: &'c NewCall) -> Result<Self> {
        let call_id = call.call_id;
        let validated = ValidatedCall::parse(call).map_err(AdmissionError::from)?;
        let policy = call
            .record
            .policy
            .as_ref()
            .ok_or(CallRecordError::NoPolicy { call_id })
            .map_err(AdmissionError::from)?;
        let timeout = ttl_micros(call.timeout, "admit")?;
        let dispatch_grace = ttl_micros(call.dispatch_grace, "admit")?;
        let claim = call.dedup.zip(validated.dedup);
        let limits = &validated.group_limits;
        let (group_limit_groups, group_limit_values) = limits
            .per_group()
            .map(|(group, limit)| (group.to_string(), i64::from(limit.get())))
            .unzip();
        Ok(Self {
            call,
            timeout,
            dispatch_grace,
            dedup: claim.map(|(spec, _terms)| record_name(&call.op, &spec)),
            request_hash: claim.map(|(spec, _terms)| hex(&spec.request_hash)),
            quotas: QuotaColumns::of(&validated.quotas),
            group_limit_default: limits.default_limit().map(|limit| i64::from(limit.get())),
            group_limit_groups,
            group_limit_values,
            timeout_ms: i64::try_from(policy.timeout_ms).unwrap_or(i64::MAX),
            encrypt_payloads: policy.encrypt_payloads,
            validated,
        })
    }

    pub(crate) async fn run(&self, backend: &PostgresBackend) -> Result<Admission> {
        let call = self.call;
        let init = call.record.encode_to_vec();
        let op = call.op.to_string();
        let call_id = call.call_id.to_string();
        let span_id = call.span_id.to_string();
        let token = call
            .forwarded_token
            .as_ref()
            .map(|token| token.expose().to_vec());
        let attempt_timeout = micros(self.validated.attempt_timeout);
        let progress_interval = micros(self.validated.progress_interval);
        let stop_grace = micros(self.validated.stop_grace);
        let stream_idle = micros(self.validated.stream_idle_timeout);
        let retention = micros(Some(self.validated.result_retention));
        let window = call
            .dedup
            .zip(self.validated.dedup)
            .and_then(|(_spec, terms)| micros(Some(terms.window)));
        let max_cached = call
            .dedup
            .zip(self.validated.dedup)
            .map(|(_spec, terms)| i64::try_from(terms.max_cached_result_bytes).unwrap_or(i64::MAX));
        let broadcast = self.validated.dispatch == Dispatch::Broadcast;
        let pattern = i32::from(self.validated.exchange_pattern);
        let sampled = is_sampled(call.record.trace.as_ref());
        let trace_id = sampled_trace_id(call.record.trace.as_ref()).unwrap_or_default();
        let kinds: Vec<&str> = self.quotas.kinds.clone();
        let rows = backend
            .mutate(
                "admit",
                &[
                    (&call_id, Type::TEXT),
                    (&op, Type::TEXT),
                    (&init, Type::BYTEA),
                    (&self.timeout, Type::INT8),
                    (&self.dispatch_grace, Type::INT8),
                    (&attempt_timeout, Type::INT8),
                    (&progress_interval, Type::INT8),
                    (&stop_grace, Type::INT8),
                    (&retention, Type::INT8),
                    (&call.record.tenant, Type::TEXT),
                    (&call.record.scope, Type::TEXT),
                    (&call.record.client_id, Type::TEXT),
                    (&self.dedup, Type::TEXT),
                    (&self.request_hash, Type::TEXT),
                    (&window, Type::INT8),
                    (&max_cached, Type::INT8),
                    (&self.group_limit_default, Type::INT8),
                    (&self.group_limit_groups, Type::TEXT_ARRAY),
                    (&self.group_limit_values, Type::INT8_ARRAY),
                    (&broadcast, Type::BOOL),
                    (&pattern, Type::INT4),
                    (&span_id, Type::TEXT),
                    (&stream_idle, Type::INT8),
                    (&call.record.caller_node, Type::TEXT),
                    (&kinds, Type::TEXT_ARRAY),
                    (&self.quotas.names, Type::TEXT_ARRAY),
                    (&self.quotas.keys, Type::TEXT_ARRAY),
                    (&self.quotas.firsts, Type::INT8_ARRAY),
                    (&self.quotas.seconds, Type::INT8_ARRAY),
                    (&token, Type::BYTEA),
                    (&sampled, Type::BOOL),
                    (&trace_id, Type::TEXT),
                    (&self.timeout_ms, Type::INT8),
                    (&self.encrypt_payloads, Type::BOOL),
                ],
            )
            .await?;
        self.outcome(only_row(&rows, "admit")?)
    }

    fn outcome(&self, row: &tokio_postgres::Row) -> Result<Admission> {
        let call_id = self.call.call_id;
        match column::<String>(row, 0)?.as_str() {
            "admitted" => Ok(Admission::Admitted {
                call_id,
                made: Made::New,
                admitted_at: ts_from_micros(column(row, 5)?)?,
                deadline: ts_from_micros(column(row, 7)?)?,
            }),
            "exists" => self.replay(row),
            "attached" => Ok(Admission::Attached {
                call_id: crate::functions::parse_stored(&column::<String>(row, 1)?, "admit")?,
                record_state: record_state(row)?,
                made: Made::New,
            }),
            "conflict" => Ok(Admission::Conflict {
                call_id: crate::functions::parse_stored(&column::<String>(row, 1)?, "admit")?,
                made: Made::New,
            }),
            "answered" => self.answered(row),
            "throttled" => Ok(Admission::Throttled {
                quota: column(row, 4)?,
                retry_after: Duration::from_micros(crate::functions::within(
                    column(row, 5)?,
                    "admit",
                )?),
            }),
            "dedup_window_beyond_time_range" => Err(AdmissionError::DedupWindow {
                call_id,
                from: ts_from_micros(column(row, 5)?)?,
            }
            .into()),
            "beyond_time_range" => Err(beyond_range(column(row, 5)?, self.call.dispatch_grace)?),
            "timeout_beyond_time_range" => Err(beyond_range(column(row, 5)?, self.call.timeout)?),
            _ => Err(unexpected("admit", "a known outcome")),
        }
    }

    /// A call id admitted already is a replay when it was sent with the same record, timeout, dispatch grace and
    /// claim, and a conflict otherwise.
    fn replay(&self, row: &tokio_postgres::Row) -> Result<Admission> {
        let claim: Option<String> = column(row, 9)?;
        let request_hash: Option<String> = column(row, 10)?;
        if self.sent(row)? && claim == self.dedup && request_hash == self.request_hash {
            Ok(Admission::Admitted {
                call_id: self.call.call_id,
                made: Made::Replay,
                admitted_at: ts_from_micros(column(row, 5)?)?,
                deadline: ts_from_micros(column(row, 7)?)?,
            })
        } else {
            Err(AdmissionError::Reused {
                call_id: self.call.call_id,
            }
            .into())
        }
    }

    /// The answer an attach or a conflict got when it was sent before, which is a replay if this is the same
    /// request.
    fn answered(&self, row: &tokio_postgres::Row) -> Result<Admission> {
        let original = crate::functions::parse_stored(&column::<String>(row, 1)?, "admit")?;
        let kind: String = column(row, 4)?;
        let admission = match kind.as_str() {
            "attached" => Admission::Attached {
                call_id: original,
                record_state: record_state(row)?,
                made: Made::Replay,
            },
            "conflict" => Admission::Conflict {
                call_id: original,
                made: Made::Replay,
            },
            _ => return Err(unexpected("admit", "an answer of attached or conflict")),
        };
        let request_hash: String = column(row, 10)?;
        let same_request = self
            .call
            .dedup
            .is_some_and(|spec| hex(&spec.request_hash) == request_hash);
        if self.sent(row)? && same_request {
            Ok(admission)
        } else {
            Err(AdmissionError::Reused {
                call_id: self.call.call_id,
            }
            .into())
        }
    }

    fn sent(&self, row: &tokio_postgres::Row) -> Result<bool> {
        let init: Vec<u8> = column(row, 6)?;
        let record = CallRecordInit::decode(init.as_slice())
            .map_err(|_undecodable| unexpected("admit", "a call record that decodes"))?;
        let admitted_at: i64 = column(row, 5)?;
        let deadline: i64 = column(row, 7)?;
        let dispatch_grace: i64 = column(row, 8)?;
        Ok(record == self.call.record
            && deadline.checked_sub(admitted_at) == Some(self.timeout)
            && dispatch_grace == self.dispatch_grace)
    }
}

fn record_state(row: &tokio_postgres::Row) -> Result<DedupRecordState> {
    let state: String = column(row, 2)?;
    let cached: bool = column(row, 3)?;
    match state.as_str() {
        "IN_FLIGHT" => Ok(DedupRecordState::InFlight),
        "COMPLETED" => Ok(DedupRecordState::Completed { cached }),
        _ => Err(unexpected("admit", "a dedup record state")),
    }
}

impl PostgresBackend {
    pub(crate) async fn admit_call(&self, call: &NewCall) -> Result<Admission> {
        Admitting::new(call)?.run(self).await
    }
}

#[cfg(test)]
#[path = "admission_test.rs"]
mod admission_test;
