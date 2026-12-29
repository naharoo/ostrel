//! Why a call was rejected, and the outcome the caller gets.

use std::fmt;
use std::time::Duration;

use ostrel_auth::authz::Denial;
use ostrel_auth::cel::{CompileError, EvaluationError};
use ostrel_auth::client::AccessTokenError;
use ostrel_auth::tenancy::TenantUnresolved;
use ostrel_auth::token_issuers::IssuedTokenError;
use ostrel_gateway_proto::detail_code::{
    FIELD_TOO_LARGE, PATTERN_UNSUPPORTED, USER_AUTH_NOT_ACCEPTED,
};
use ostrel_gateway_proto::identifiers::{CallId, GroupName, GroupNameError};
use ostrel_gateway_proto::ostrel::Dispatch;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    ExchangePattern, Executed, Outcome, OutcomeCode, QuotaLimit, RejectReason,
};
use ostrel_registry::op_policy::PolicyField;
use ostrel_registry::schema_validation::PayloadError;

use crate::admission::custom_metadata::MetadataViolation;
use crate::admission::field_bounds::FieldTooLarge;
use crate::admission::idempotency_key::KeyError;
use crate::attachments::result_expired_outcome;
use crate::capabilities::StreamsNotListed;
use crate::json_transcoding::TranscodeError;
use crate::policy_snapshot::UnrepresentableDuration;
use crate::quotas::definition::{QuotaDefinitionError, QuotaTerms};

/// What a caller whose SDK this release of Ostrel no longer serves is told. Which SDK it was reaches the
/// node's log, not the caller, which sent it.
const SDK_UNSUPPORTED: &str = "the sdk of this request is older than this release of Ostrel serves";

/// Why a call was rejected before it reached the Backend.
#[derive(Debug, Clone, PartialEq)]
pub enum Rejection {
    ClientTokenMissing,
    /// An `authorization` header that is not text. Naming what is wrong with a credential helps guessing at
    /// one, so the header's own shape is all a refusal describes.
    AuthorizationNotText,
    /// An `authorization` header that carries no bearer token.
    AuthorizationNotABearerToken,
    ClientTokenInvalid(AccessTokenError),
    UserTokenRequired,
    /// A user token on a listener with `accept_user_auth: false`, refused before it is read.
    UserAuthNotAccepted,
    UserTokenInvalid(IssuedTokenError),
    TenantUnresolved(TenantUnresolved),
    UnknownOp,
    OpNotExposed,
    /// The SDK the request comes from is older than this release of Ostrel serves.
    SdkUnsupported,
    OpInvalid,
    ExpressionUncompilable {
        field: PolicyField,
        error: CompileError,
    },
    PolicyUnrepresentable(UnrepresentableDuration),
    ListenerUnsupported {
        exchange_pattern: ExchangePattern,
        dispatch: Dispatch,
    },
    /// A streaming op asked of a caller that does not list the `streams` capability.
    StreamsNotListed(StreamsNotListed),
    PayloadMissing,
    /// A stream-request or channel whose header carries no first item, though its call rules read the request.
    FirstItemRequired {
        read_by: String,
    },
    Payload(PayloadError),
    /// A JSON body that is not the JSON of the op's request message.
    JsonPayload(TranscodeError),
    Metadata(MetadataViolation),
    /// A field of the frame over the bound that keeps a payload at its cap carried.
    FieldTooLarge(FieldTooLarge),
    PermissionDenied(Denial),
    TimeoutNotPositive,
    TimeoutUnderAMillisecond,
    WaitForResponderNegative,
    IdempotencyKeyNotAccepted,
    /// The key of the call is missing where the op requires one, or is not a key.
    IdempotencyKey(KeyError),
    /// The call claims an idempotency key and its caller has no identity that defines a dedup scope.
    IdempotencyScopeAnonymous,
    TargetGroupNotTargeted,
    TargetGroupMissing,
    TargetGroupInvalid(GroupNameError),
    TargetUnresolved(EvaluationError),
    TargetNotAGroup(GroupNameError),
    TargetGroupMismatch {
        requested: GroupName,
    },
    ScopeUnresolved(EvaluationError),
    /// A quota that applies to the call cannot be enforced as written.
    QuotaDefinition(QuotaDefinitionError),
    QuotaKeyUnresolved(EvaluationError),
    /// A node's own share of a quota cannot be enforced as the quota is defined.
    AdmissionInvalid(String),
    DeadlineUnrepresentable,
}

impl Rejection {
    /// The reason the caller is told, which never says more than the spec allows.
    pub fn reason(&self) -> RejectReason {
        match self {
            Self::ClientTokenMissing
            | Self::AuthorizationNotText
            | Self::AuthorizationNotABearerToken
            | Self::ClientTokenInvalid(_)
            | Self::UserTokenRequired
            | Self::UserAuthNotAccepted
            | Self::UserTokenInvalid(_) => RejectReason::Unauthenticated,
            Self::UnknownOp | Self::OpNotExposed => RejectReason::NotFound,
            Self::SdkUnsupported => RejectReason::SdkUnsupported,
            Self::OpInvalid
            | Self::ExpressionUncompilable { .. }
            | Self::PolicyUnrepresentable(_)
            | Self::QuotaDefinition(_)
            | Self::AdmissionInvalid(_) => RejectReason::PolicyInvalid,
            Self::ListenerUnsupported { .. } | Self::StreamsNotListed(_) => {
                RejectReason::Unsupported
            }
            Self::Payload(PayloadError::TooLarge { .. }) => RejectReason::PayloadTooLarge,
            Self::TenantUnresolved(_)
            | Self::PayloadMissing
            | Self::FirstItemRequired { .. }
            | Self::Payload(_)
            | Self::JsonPayload(_)
            | Self::Metadata(_)
            | Self::FieldTooLarge(_)
            | Self::TimeoutNotPositive
            | Self::TimeoutUnderAMillisecond
            | Self::WaitForResponderNegative
            | Self::IdempotencyKeyNotAccepted
            | Self::IdempotencyKey(_)
            | Self::IdempotencyScopeAnonymous
            | Self::TargetGroupNotTargeted
            | Self::TargetGroupMissing
            | Self::TargetGroupInvalid(_)
            | Self::TargetUnresolved(_)
            | Self::TargetNotAGroup(_)
            | Self::TargetGroupMismatch { .. }
            | Self::ScopeUnresolved(_)
            | Self::QuotaKeyUnresolved(_)
            | Self::DeadlineUnrepresentable => RejectReason::InvalidArgument,
            Self::PermissionDenied(_) => RejectReason::PermissionDenied,
        }
    }

    /// The machine code the caller is told, empty where the rejection has none.
    pub fn detail_code(&self) -> &'static str {
        if matches!(self, Self::UserAuthNotAccepted) {
            USER_AUTH_NOT_ACCEPTED
        } else if matches!(self, Self::FieldTooLarge(_)) {
            FIELD_TOO_LARGE
        } else if matches!(self, Self::ListenerUnsupported { .. }) {
            PATTERN_UNSUPPORTED
        } else {
            ""
        }
    }

    /// The detail the caller is told, in the words of the gRPC edge.
    pub fn detail(&self) -> String {
        self.detail_via(CredentialCarrier::Metadata)
    }

    /// The detail the caller is told, naming what carries its credentials as the caller knows it. The
    /// judgement of a request is the same on every edge, and only this text is each edge's own.
    pub fn detail_via(&self, carrier: CredentialCarrier) -> String {
        match self {
            Self::AuthorizationNotText => {
                format!("the authorization {} is not text", carrier.name())
            }
            Self::AuthorizationNotABearerToken => {
                format!(
                    "the authorization {} carries no bearer token",
                    carrier.name()
                )
            }
            Self::Payload(error) => error.to_string(),
            Self::AdmissionInvalid(detail) => detail.clone(),
            Self::Metadata(violation) => violation.to_string(),
            Self::FieldTooLarge(too_large) => too_large.to_string(),
            Self::TargetGroupInvalid(error) | Self::TargetNotAGroup(error) => error.to_string(),
            Self::ExpressionUncompilable { field, .. } => format!(
                "the op's {} does not compile under the current configuration",
                field.path()
            ),
            Self::PolicyUnrepresentable(unrepresentable) => {
                format!("the op's {} is out of range", unrepresentable.field.path())
            }
            Self::StreamsNotListed(missing) => missing.to_string(),
            Self::FirstItemRequired { read_by } => first_item_required(read_by),
            Self::ListenerUnsupported {
                exchange_pattern,
                dispatch,
            } => format!(
                "the listener cannot carry the {} exchange pattern with {} dispatch",
                exchange_pattern.as_str_name(),
                dispatch.as_str_name()
            ),
            Self::ClientTokenMissing
            | Self::ClientTokenInvalid(_)
            | Self::UserTokenRequired
            | Self::UserAuthNotAccepted
            | Self::UserTokenInvalid(_)
            | Self::TenantUnresolved(_)
            | Self::UnknownOp
            | Self::OpNotExposed
            | Self::SdkUnsupported
            | Self::OpInvalid
            | Self::PayloadMissing
            | Self::JsonPayload(_)
            | Self::PermissionDenied(_)
            | Self::TimeoutNotPositive
            | Self::TimeoutUnderAMillisecond
            | Self::WaitForResponderNegative
            | Self::IdempotencyKeyNotAccepted
            | Self::IdempotencyKey(_)
            | Self::IdempotencyScopeAnonymous
            | Self::TargetGroupNotTargeted
            | Self::TargetGroupMissing
            | Self::TargetUnresolved(_)
            | Self::TargetGroupMismatch { .. }
            | Self::ScopeUnresolved(_)
            | Self::QuotaDefinition(_)
            | Self::QuotaKeyUnresolved(_)
            | Self::DeadlineUnrepresentable => self.to_string(),
        }
    }
}

impl fmt::Display for Rejection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ClientTokenMissing => f.write_str("the client access token is missing"),
            Self::AuthorizationNotText | Self::AuthorizationNotABearerToken => {
                f.write_str(&self.detail_via(CredentialCarrier::Unspecified))
            }
            Self::ClientTokenInvalid(_) => f.write_str("the client access token is not valid"),
            Self::UserTokenRequired => f.write_str("a user token is required"),
            Self::UserAuthNotAccepted => f.write_str("the listener does not accept user tokens"),
            Self::UserTokenInvalid(_) => f.write_str("the user token is not valid"),
            Self::TenantUnresolved(_) => f.write_str("the caller's tenant could not be resolved"),
            Self::UnknownOp | Self::OpNotExposed => f.write_str("unknown op"),
            Self::SdkUnsupported => f.write_str(SDK_UNSUPPORTED),
            Self::OpInvalid => f.write_str("the op is invalid under the current configuration"),
            Self::ExpressionUncompilable { field, .. } => write!(
                f,
                "the op's {} does not compile under the current configuration",
                field.path()
            ),
            Self::PolicyUnrepresentable(unrepresentable) => {
                write!(
                    f,
                    "the op's {} is out of range",
                    unrepresentable.field.path()
                )
            }
            Self::ListenerUnsupported {
                exchange_pattern,
                dispatch,
            } => write!(
                f,
                "the listener cannot carry the {} exchange pattern with {} dispatch",
                exchange_pattern.as_str_name(),
                dispatch.as_str_name()
            ),
            Self::StreamsNotListed(missing) => write!(f, "{missing}"),
            Self::PayloadMissing => f.write_str("the call has no request payload"),
            Self::FirstItemRequired { read_by } => f.write_str(&first_item_required(read_by)),
            Self::Payload(error) => write!(f, "{error}"),
            Self::JsonPayload(error) => write!(f, "{error}"),
            Self::Metadata(violation) => write!(f, "{violation}"),
            Self::FieldTooLarge(too_large) => write!(f, "{too_large}"),
            Self::PermissionDenied(_) => f.write_str("permission denied"),
            Self::TimeoutNotPositive => f.write_str("the caller's timeout is not positive"),
            Self::TimeoutUnderAMillisecond => {
                f.write_str("the caller's timeout is under a millisecond")
            }
            Self::WaitForResponderNegative => {
                f.write_str("the caller's wait_for_responder is negative")
            }
            Self::IdempotencyKeyNotAccepted => {
                f.write_str("the op does not take an idempotency key")
            }
            Self::IdempotencyKey(error) => write!(f, "{error}"),
            Self::IdempotencyScopeAnonymous => f.write_str(
                "the call claims an idempotency key and its caller has no identity to scope it by",
            ),
            Self::TargetGroupNotTargeted => f.write_str("the op does not select target groups"),
            Self::TargetGroupMissing => f.write_str("the op requires a target group"),
            Self::TargetGroupInvalid(error) => write!(f, "{error}"),
            Self::TargetUnresolved(_) => f.write_str("the op's target group could not be resolved"),
            Self::TargetNotAGroup(error) => {
                write!(f, "the op's target group is not a group name: {error}")
            }
            Self::TargetGroupMismatch { requested } => {
                write!(f, "target_group {requested} is not the op's target group")
            }
            Self::ScopeUnresolved(_) => f.write_str("the call's dedup scope could not be resolved"),
            Self::QuotaDefinition(error) => write!(f, "{error}"),
            Self::QuotaKeyUnresolved(_) => {
                f.write_str("a quota's key could not be computed for the call")
            }
            Self::AdmissionInvalid(detail) => f.write_str(detail),
            Self::DeadlineUnrepresentable => f.write_str("the call's deadline is out of range"),
        }
    }
}

fn first_item_required(read_by: &str) -> String {
    format!(
        "the header carries no first item, which the op's {read_by} reads: send the first item as the header payload"
    )
}

/// What carries the credentials of a request on the wire, which the text of a refusal names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialCarrier {
    /// gRPC metadata.
    Metadata,
    /// HTTP headers.
    Header,
    /// None of them: where a refusal is written down by something that is not the caller's answer.
    Unspecified,
}

impl CredentialCarrier {
    fn name(self) -> &'static str {
        match self {
            Self::Metadata => "metadata",
            Self::Header => "header",
            Self::Unspecified => "credential",
        }
    }
}

/// How a call ended before or at its admission.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum AdmissionError {
    #[error("{0}")]
    Rejected(Rejection),
    #[error("the backend is unavailable")]
    Unavailable,
    #[error("the contract of the op is being deleted")]
    ContractBeingDeleted,
    /// The node refused the admission before it asked the Backend anything, because recent admissions went
    /// unconfirmed.
    #[error("the node refuses admissions ahead of the backend")]
    BackendNotConfirming,
    /// The node refused the admission before it asked the Backend anything, because the queue of admissions
    /// waiting for a place under the cap held its bound.
    #[error("the node's admission queue is full")]
    AdmissionQueueFull,
    /// The node refused the admission before it asked the Backend anything, because the deadline of the call
    /// passed while it waited for its turn.
    #[error("the deadline of the call passed before its admission was sent to the backend")]
    AdmissionDeadlinePassed,
    #[error("the quota {quota} is used up")]
    Throttled {
        quota: String,
        retry_after: Duration,
        /// What the quota allows, when the admission knows it.
        terms: Option<QuotaTerms>,
    },
    #[error("the backend did not confirm the admission")]
    BackendAmbiguous { call_id: CallId },
    #[error("the backend contradicted the admission")]
    BackendContradicted { call_id: CallId },
    /// The Backend found the admission invalid, which the node built from values it validated: nothing was
    /// admitted, and the caller is shown nothing of why.
    #[error("the backend found the admission invalid")]
    BackendRefused,
    /// The key to envelope the call's payloads with cannot be had: nothing was written.
    #[error("the key for the call's payloads is unavailable")]
    KeyUnavailable,
    /// Another request holds the key; `call_id` is the call it was made for.
    #[error("the idempotency key is held by call {call_id} for another request")]
    IdempotencyConflict { call_id: CallId },
    /// The call that holds the key finished, and its result is not the one the Dedup Record kept.
    #[error("call {call_id} finished and its result was not kept")]
    ResultExpired {
        call_id: CallId,
        code: OutcomeCode,
        executed: Executed,
        attempts: u32,
    },
}

impl From<StreamsNotListed> for Rejection {
    fn from(missing: StreamsNotListed) -> Self {
        Self::StreamsNotListed(missing)
    }
}

impl From<FieldTooLarge> for Rejection {
    fn from(too_large: FieldTooLarge) -> Self {
        Self::FieldTooLarge(too_large)
    }
}

impl From<MetadataViolation> for Rejection {
    fn from(violation: MetadataViolation) -> Self {
        Self::Metadata(violation)
    }
}

impl From<Rejection> for AdmissionError {
    fn from(rejection: Rejection) -> Self {
        Self::Rejected(rejection)
    }
}

fn contract_being_deleted() -> Outcome {
    Outcome {
        code: OutcomeCode::Unavailable.into(),
        executed: Executed::No.into(),
        detail: "the contract of the op is being deleted; the call was not admitted".to_owned(),
        detail_code: "CONTRACT_BEING_DELETED".to_owned(),
        ..Outcome::default()
    }
}

impl AdmissionError {
    /// The outcome code under which a refused call is counted: the one the caller gets, or none where the call
    /// may exist and is counted when it ends.
    pub fn counted_outcome(&self) -> Option<OutcomeCode> {
        match self {
            Self::BackendAmbiguous { .. } | Self::BackendContradicted { .. } => None,
            Self::Rejected(_)
            | Self::Unavailable
            | Self::ContractBeingDeleted
            | Self::BackendNotConfirming
            | Self::AdmissionQueueFull
            | Self::AdmissionDeadlinePassed
            | Self::Throttled { .. }
            | Self::BackendRefused
            | Self::KeyUnavailable
            | Self::IdempotencyConflict { .. }
            | Self::ResultExpired { .. } => Some(self.outcome().code()),
        }
    }

    /// The outcome the caller gets, told in the words of the gRPC edge.
    pub fn outcome(&self) -> Outcome {
        self.outcome_via(CredentialCarrier::Metadata)
    }

    /// The outcome the caller gets, naming what carries its credentials as the caller knows it.
    pub fn outcome_via(&self, carrier: CredentialCarrier) -> Outcome {
        match self {
            Self::Rejected(rejection) => Outcome {
                code: OutcomeCode::Rejected.into(),
                executed: Executed::No.into(),
                reject_reason: rejection.reason().into(),
                detail: rejection.detail_via(carrier),
                detail_code: rejection.detail_code().to_owned(),
                ..Outcome::default()
            },
            Self::Unavailable => Outcome {
                code: OutcomeCode::Unavailable.into(),
                executed: Executed::No.into(),
                detail: "the backend is unavailable".to_owned(),
                ..Outcome::default()
            },
            Self::ContractBeingDeleted => contract_being_deleted(),
            Self::BackendNotConfirming => Outcome {
                code: OutcomeCode::Unavailable.into(),
                executed: Executed::No.into(),
                detail:
                    "the node refuses admissions ahead of the backend because recent admissions \
                         went unconfirmed; it is probing the backend"
                        .to_owned(),
                detail_code: "BACKEND_NOT_CONFIRMING".to_owned(),
                ..Outcome::default()
            },
            Self::AdmissionQueueFull => Outcome {
                code: OutcomeCode::Unavailable.into(),
                executed: Executed::No.into(),
                detail: "the node's admission queue is full; the call was not sent to the backend"
                    .to_owned(),
                detail_code: "ADMISSION_QUEUE_FULL".to_owned(),
                ..Outcome::default()
            },
            Self::AdmissionDeadlinePassed => Outcome {
                code: OutcomeCode::Unavailable.into(),
                executed: Executed::No.into(),
                detail: "the deadline of the call passed while it waited to be admitted; it was not sent to the backend"
                    .to_owned(),
                detail_code: "ADMISSION_DEADLINE_PASSED".to_owned(),
                ..Outcome::default()
            },
            Self::Throttled {
                quota,
                retry_after,
                terms,
            } => Outcome {
                code: OutcomeCode::Throttled.into(),
                executed: Executed::No.into(),
                detail: format!("the quota {quota} is used up"),
                retry_after: prost_types::Duration::try_from(*retry_after).ok(),
                quota_limit: terms.map(|terms| Box::new(quota_limit(quota, terms))),
                ..Outcome::default()
            },
            Self::BackendAmbiguous { call_id } => Outcome {
                code: OutcomeCode::Internal.into(),
                executed: Executed::Unknown.into(),
                detail: "the backend did not confirm the admission; attach with the call id"
                    .to_owned(),
                detail_code: "BACKEND_AMBIGUOUS".to_owned(),
                call_id: call_id.to_string(),
                ..Outcome::default()
            },
            Self::BackendContradicted { call_id } => Outcome {
                code: OutcomeCode::Internal.into(),
                executed: Executed::Unknown.into(),
                detail: "internal error".to_owned(),
                call_id: call_id.to_string(),
                ..Outcome::default()
            },
            Self::BackendRefused => Outcome {
                code: OutcomeCode::Internal.into(),
                executed: Executed::No.into(),
                detail: "internal error".to_owned(),
                ..Outcome::default()
            },
            Self::KeyUnavailable => Outcome {
                code: OutcomeCode::Internal.into(),
                executed: Executed::No.into(),
                detail: "the key for the call's payloads is unavailable".to_owned(),
                detail_code: "KEY_UNAVAILABLE".to_owned(),
                ..Outcome::default()
            },
            Self::IdempotencyConflict { call_id } => Outcome {
                code: OutcomeCode::IdempotencyConflict.into(),
                executed: Executed::No.into(),
                detail: "the idempotency key is held by another request".to_owned(),
                call_id: call_id.to_string(),
                ..Outcome::default()
            },
            Self::ResultExpired {
                call_id,
                code,
                executed,
                attempts,
            } => result_expired_outcome(*call_id, *code, *executed, *attempts),
        }
    }
}

#[cfg(test)]
#[path = "rejection_test.rs"]
mod rejection_test;

/// What a quota allows, as the caller of a throttled call is told: a rate quota's burst with the time that
/// burst takes to refill, and a concurrency quota's maximum with no window.
fn quota_limit(quota: &str, terms: QuotaTerms) -> QuotaLimit {
    let (limit, window) = match terms {
        QuotaTerms::Rate {
            rate_per_second,
            burst,
        } => (
            burst,
            Duration::try_from_secs_f64(f64::from(burst) / rate_per_second)
                .ok()
                .and_then(|window| prost_types::Duration::try_from(window).ok()),
        ),
        QuotaTerms::Concurrency { max_in_flight } => (max_in_flight, None),
    };
    QuotaLimit {
        quota: quota.to_owned(),
        limit,
        window,
    }
}
