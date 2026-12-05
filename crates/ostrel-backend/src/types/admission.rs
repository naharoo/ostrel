use std::time::Duration;

use ostrel_proto::identifiers::{CallId, GroupName, GroupNameError, OpId, Ts};
use ostrel_proto::ostrel::Dispatch;
use ostrel_proto::ostrel::gateway::v1::ExchangePattern;

use ostrel_proto::ostrel::internal::v1::CallRecordInit;

use super::calls::NewCall;
use super::contracts::RevisionNumber;
use super::dedup::DedupTerms;
use super::group_limits::{GroupLimits, GroupLimitsError};
use super::quota::{QuotaTerms, QuotaTermsError};

/// A feature a call, dispatch or transition may ask for that an adapter does not support yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnsupportedFeature {
    Dedup,
    ExactQuotas,
    GroupMaxInFlight,
    Broadcast,
    UnassignedQueue,
    AvoidSession,
    Retries,
    Waiting,
    Streams,
    RevisionRetention,
}

impl std::fmt::Display for UnsupportedFeature {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Dedup => "deduplication",
            Self::ExactQuotas => "EXACT-mode quotas",
            Self::GroupMaxInFlight => "group_max_in_flight",
            Self::Broadcast => "Broadcast dispatch",
            Self::UnassignedQueue => "the unassigned queue",
            Self::AvoidSession => "avoid_session",
            Self::Retries => "retries and redelivery",
            Self::Waiting => "waiting for a live registration",
            Self::Streams => "streams",
            Self::RevisionRetention => "revision retention",
        })
    }
}

/// The values a Backend reads from a call's record after parsing it once at admission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedCall {
    pub revision: RevisionNumber,
    pub exchange_pattern: ExchangePattern,
    pub idempotency_key: Option<String>,
    pub attempt_timeout: Option<Duration>,
    pub progress_interval: Option<Duration>,
    /// How long a stopping attempt may run before it counts as gone (`housekeeping.stop_grace`); none when
    /// unset.
    pub stop_grace: Option<Duration>,
    /// How long the call keeps its result once completed (`result_retention`); zero keeps none.
    pub result_retention: Duration,
    /// The quotas the call is checked against, in the order its record names them.
    pub quotas: Vec<QuotaTerms>,
    /// The group a TARGETED call is pinned to; none when its op selects no target.
    pub pinned_group: Option<GroupName>,
    /// The terms of the call's Dedup Record; none when the call claims no record.
    pub dedup: Option<DedupTerms>,
    /// How many of the call's op may run in one group at once.
    pub group_limits: GroupLimits,
}

/// The group a call's record says it is pinned to, parsed once; `None` when the record names none.
pub fn pinned_group(record: &CallRecordInit) -> Result<Option<GroupName>, GroupNameError> {
    Some(record.pinned_group.as_str())
        .filter(|group| !group.is_empty())
        .map(GroupName::try_from)
        .transpose()
}

/// Why a call's record does not describe the call it is admitted as.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CallRecordError {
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
    #[error(
        "the record of call {call_id} names pinned group {named:?}, which is not a group name: {error}"
    )]
    PinnedGroupNotAGroup {
        call_id: CallId,
        named: String,
        error: GroupNameError,
    },
    #[error("call {call_id} claims a Dedup Record but its policy snapshot has no idempotency")]
    DedupWithoutPolicy { call_id: CallId },
    #[error("call {call_id} claims a Dedup Record but its idempotency window is zero")]
    ZeroDedupWindow { call_id: CallId },
    #[error("call {call_id} claims a Dedup Record but its record has no idempotency key")]
    DedupWithoutKey { call_id: CallId },
    #[error("call {call_id} names quota {quota:?}, whose terms cannot be enforced: {error}")]
    Quota {
        call_id: CallId,
        quota: String,
        error: QuotaTermsError,
    },
    #[error("call {call_id} names quota {quota:?} twice for one key")]
    RepeatedQuota { call_id: CallId, quota: String },
    #[error(
        "the policy snapshot of call {call_id} has group limits that cannot be enforced: {error}"
    )]
    GroupLimits {
        call_id: CallId,
        error: GroupLimitsError,
    },
    #[error("call {call_id} needs {feature}, which the Backend does not support yet")]
    Unsupported {
        call_id: CallId,
        feature: UnsupportedFeature,
    },
}

impl ValidatedCall {
    /// Parses a call's record once, at admission: the record must describe the call it is admitted as and
    /// ask for nothing a Backend cannot do.
    pub fn parse(call: &NewCall) -> Result<Self, CallRecordError> {
        let call_id = call.call_id;
        let record = &call.record;
        if record.call_id != call_id.to_string() {
            return Err(CallRecordError::OtherCall {
                call_id,
                named: record.call_id.clone(),
            });
        }
        if record.op_id != call.op.to_string() {
            return Err(CallRecordError::OtherOp {
                call_id,
                op: call.op.clone(),
                named: record.op_id.clone(),
            });
        }
        let revision = RevisionNumber::try_from(record.revision)
            .map_err(|_zero| CallRecordError::RevisionZero { call_id })?;
        let exchange_pattern = match ExchangePattern::try_from(record.exchange_pattern) {
            Ok(ExchangePattern::Unspecified) | Err(_) => {
                return Err(CallRecordError::UnknownExchangePattern {
                    call_id,
                    value: record.exchange_pattern,
                });
            }
            Ok(pattern) => pattern,
        };
        let policy = record
            .policy
            .as_ref()
            .ok_or(CallRecordError::NoPolicy { call_id })?;
        match Dispatch::try_from(policy.dispatch) {
            Ok(Dispatch::Unspecified) | Err(_) => {
                return Err(CallRecordError::UnknownDispatch {
                    call_id,
                    value: policy.dispatch,
                });
            }
            Ok(_) => {}
        }
        check_supported(call, policy)?;
        let dedup = dedup_terms(call, policy)?;
        let group_limits = GroupLimits::parse(policy.group_max_in_flight.as_ref())
            .map_err(|error| CallRecordError::GroupLimits { call_id, error })?;
        let quotas = quota_terms(call)?;
        let attempt_timeout = timer(policy.attempt_timeout_ms)
            .map_err(|_zero| CallRecordError::ZeroAttemptTimeout { call_id })?;
        let progress_interval = timer(policy.progress_interval_ms)
            .map_err(|_zero| CallRecordError::ZeroProgressInterval { call_id })?;
        let group =
            pinned_group(record).map_err(|error| CallRecordError::PinnedGroupNotAGroup {
                call_id,
                named: record.pinned_group.clone(),
                error,
            })?;
        Ok(Self {
            revision,
            exchange_pattern,
            idempotency_key: Some(record.idempotency_key.clone()).filter(|key| !key.is_empty()),
            attempt_timeout,
            progress_interval,
            stop_grace: Some(Duration::from_millis(record.stop_grace_ms))
                .filter(|stop_grace| !stop_grace.is_zero()),
            result_retention: Duration::from_millis(policy.result_retention_ms),
            quotas,
            pinned_group: group,
            dedup,
            group_limits,
        })
    }
}

impl TryFrom<&NewCall> for ValidatedCall {
    type Error = CallRecordError;

    fn try_from(call: &NewCall) -> Result<Self, Self::Error> {
        Self::parse(call)
    }
}

impl From<CallRecordError> for crate::BackendError {
    fn from(error: CallRecordError) -> Self {
        Self::Invalid {
            detail: error.to_string(),
        }
    }
}

fn check_supported(
    call: &NewCall,
    policy: &ostrel_proto::ostrel::internal::v1::PolicySnapshot,
) -> Result<(), CallRecordError> {
    let call_id = call.call_id;
    let unsupported = |feature| CallRecordError::Unsupported { call_id, feature };
    if policy.dispatch == i32::from(Dispatch::Broadcast) {
        return Err(unsupported(UnsupportedFeature::Broadcast));
    }
    Ok(())
}

fn quota_terms(call: &NewCall) -> Result<Vec<QuotaTerms>, CallRecordError> {
    let call_id = call.call_id;
    let mut terms: Vec<QuotaTerms> = Vec::with_capacity(call.quotas.len());
    for check in &call.quotas {
        let parsed = QuotaTerms::of(check).map_err(|error| CallRecordError::Quota {
            call_id,
            quota: check.name().to_owned(),
            error,
        })?;
        if terms
            .iter()
            .any(|earlier| earlier.key_hash() == parsed.key_hash())
        {
            return Err(CallRecordError::RepeatedQuota {
                call_id,
                quota: check.name().to_owned(),
            });
        }
        terms.push(parsed);
    }
    Ok(terms)
}

fn dedup_terms(
    call: &NewCall,
    policy: &ostrel_proto::ostrel::internal::v1::PolicySnapshot,
) -> Result<Option<DedupTerms>, CallRecordError> {
    if call.dedup.is_none() {
        return Ok(None);
    }
    let call_id = call.call_id;
    let idempotency = policy
        .idempotency
        .as_ref()
        .ok_or(CallRecordError::DedupWithoutPolicy { call_id })?;
    if idempotency.window_ms == 0 {
        return Err(CallRecordError::ZeroDedupWindow { call_id });
    }
    if call.record.idempotency_key.is_empty() {
        return Err(CallRecordError::DedupWithoutKey { call_id });
    }
    Ok(Some(DedupTerms {
        window: Duration::from_millis(idempotency.window_ms),
        max_cached_result_bytes: idempotency.max_cached_result_bytes,
    }))
}

fn timer(milliseconds: Option<u64>) -> Result<Option<Duration>, ZeroTimer> {
    match milliseconds {
        None => Ok(None),
        Some(0) => Err(ZeroTimer),
        Some(milliseconds) => Ok(Some(Duration::from_millis(milliseconds))),
    }
}

struct ZeroTimer;

/// The longest cancel reason, in characters, which reaches the responder and the audit log.
const MAX_REASON_CHARACTERS: usize = 256;

/// A cancel reason no longer than 256 Unicode scalar values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CancelReason(String);

/// Why a cancel reason cannot be passed to a Backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CancelReasonError {
    #[error("a cancel reason has {characters} characters, more than {MAX_REASON_CHARACTERS}")]
    TooLong { characters: usize },
}

impl From<TtlError> for crate::BackendError {
    fn from(error: TtlError) -> Self {
        Self::Invalid {
            detail: error.to_string(),
        }
    }
}

impl CancelReason {
    /// The longest cancel reason, in characters, which reaches the responder and the audit log.
    pub const MAX_CHARACTERS: usize = MAX_REASON_CHARACTERS;

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_string(self) -> String {
        self.0
    }
}

impl TryFrom<String> for CancelReason {
    type Error = CancelReasonError;

    fn try_from(reason: String) -> Result<Self, Self::Error> {
        let characters = reason.chars().count();
        if characters > Self::MAX_CHARACTERS {
            return Err(CancelReasonError::TooLong { characters });
        }
        Ok(Self(reason))
    }
}

impl TryFrom<&str> for CancelReason {
    type Error = CancelReasonError;

    fn try_from(reason: &str) -> Result<Self, Self::Error> {
        Self::try_from(reason.to_owned())
    }
}

impl From<CancelReasonError> for crate::BackendError {
    fn from(error: CancelReasonError) -> Self {
        Self::Invalid {
            detail: error.to_string(),
        }
    }
}

/// A time-to-live that is longer than zero and a whole number of microseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ttl(Duration);

/// Why a time-to-live cannot be used by a Backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TtlError {
    #[error("a ttl must be longer than zero")]
    Zero,
    #[error("a ttl of {ttl:?} is not a whole number of microseconds")]
    NotWholeMicroseconds { ttl: Duration },
    #[error("a ttl of {ttl:?} is longer than the backend time range")]
    TooLong { ttl: Duration },
    #[error("a ttl of {ttl:?} from {from} ends beyond the backend time range")]
    OutOfRange { from: Ts, ttl: Duration },
    #[error("a ttl of {ttl:?} from {from} ends beyond the backend time range")]
    EndsBeyondRange { from: Ts, ttl: Duration },
}

impl Ttl {
    pub fn new(ttl: Duration) -> Result<Self, TtlError> {
        if ttl.is_zero() {
            return Err(TtlError::Zero);
        }
        if !ttl.subsec_nanos().is_multiple_of(1_000) {
            return Err(TtlError::NotWholeMicroseconds { ttl });
        }
        Ok(Self(ttl))
    }

    pub fn micros(self) -> u128 {
        self.0.as_micros()
    }

    pub fn within_range(ttl: Duration, maximum_micros: u128) -> Result<Self, TtlError> {
        let ttl = Self::new(ttl)?;
        if ttl.micros() > maximum_micros {
            return Err(TtlError::TooLong { ttl: ttl.0 });
        }
        Ok(ttl)
    }

    pub fn duration(self) -> Duration {
        self.0
    }
}

/// When something kept for `ttl` from `now` expires.
pub fn expires_at(now: Ts, ttl: Duration) -> Result<Ts, TtlError> {
    let ttl = Ttl::new(ttl)?;
    i64::try_from(ttl.micros())
        .ok()
        .and_then(|ttl_micros| now.unix_micros().checked_add(ttl_micros))
        .and_then(|end_micros| Ts::try_from(end_micros).ok())
        .ok_or(TtlError::OutOfRange {
            from: now,
            ttl: ttl.0,
        })
}

#[cfg(test)]
#[path = "admission_test.rs"]
mod admission_test;
