use std::time::Duration;

use ostrel_auth::authz::Denial;
use ostrel_auth::cel::{CompileError, EvaluationError};
use ostrel_auth::client::AccessTokenError;
use ostrel_auth::jwt::ClaimError;
use ostrel_auth::tenancy::TenantUnresolved;
use ostrel_auth::token_issuers::IssuedTokenError;
use ostrel_config::{ByteSize, ConfigDuration};
use ostrel_proto::identifiers::{CallId, GroupNameError};
use ostrel_proto::ostrel::Dispatch;
use ostrel_proto::ostrel::gateway::v1::{ExchangePattern, Executed, OutcomeCode, RejectReason};
use ostrel_registry::op_policy::PolicyField;
use ostrel_registry::schema_validation::PayloadError;

use super::*;
use crate::admission::custom_metadata::MetadataViolation;
use crate::admission::idempotency_key::KeyError;
use crate::capabilities::{Party, StreamsNotListed};
use crate::policy_snapshot::UnrepresentableDuration;
use crate::quotas::definition::QuotaDefinitionError;
use crate::supported_semantics::UnsupportedFeature;

fn missing_value() -> EvaluationError {
    EvaluationError::MissingValue {
        message: "no such key: tenant".to_owned(),
    }
}

fn rejected(reason: RejectReason, detail: &str) -> Outcome {
    Outcome {
        code: OutcomeCode::Rejected.into(),
        executed: Executed::No.into(),
        reject_reason: reason.into(),
        detail: detail.to_owned(),
        ..Outcome::default()
    }
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one case per admission step, each with its reason"
)]
fn every_rejection_has_the_reject_reason_of_its_admission_step() {
    let rejections = [
        (Rejection::ClientTokenMissing, RejectReason::Unauthenticated),
        (
            Rejection::ClientTokenInvalid(AccessTokenError::MissingClientId),
            RejectReason::Unauthenticated,
        ),
        (Rejection::UserTokenRequired, RejectReason::Unauthenticated),
        (
            Rejection::UserAuthNotAccepted,
            RejectReason::Unauthenticated,
        ),
        (
            Rejection::UserTokenInvalid(IssuedTokenError::MissingIssuer),
            RejectReason::Unauthenticated,
        ),
        (
            Rejection::TenantUnresolved(TenantUnresolved(missing_value())),
            RejectReason::InvalidArgument,
        ),
        (Rejection::UnknownOp, RejectReason::NotFound),
        (Rejection::OpNotExposed, RejectReason::NotFound),
        (Rejection::OpInvalid, RejectReason::PolicyInvalid),
        (
            Rejection::ExpressionUncompilable {
                field: PolicyField::AuthzCall,
                error: CompileError::Syntax {
                    message: "unexpected end".to_owned(),
                },
            },
            RejectReason::PolicyInvalid,
        ),
        (
            Rejection::PolicyUnrepresentable(UnrepresentableDuration {
                field: PolicyField::ResultRetention,
                duration: ConfigDuration::MAX,
            }),
            RejectReason::PolicyInvalid,
        ),
        (
            Rejection::ListenerUnsupported {
                exchange_pattern: ExchangePattern::Channel,
                dispatch: Dispatch::Unicast,
            },
            RejectReason::Unsupported,
        ),
        (
            Rejection::NotYetSupported(UnsupportedFeature::PayloadEncryption),
            RejectReason::Unsupported,
        ),
        (
            Rejection::StreamsNotListed(StreamsNotListed {
                party: Party::Caller,
                exchange_pattern: ExchangePattern::Channel,
            }),
            RejectReason::Unsupported,
        ),
        (Rejection::PayloadMissing, RejectReason::InvalidArgument),
        (
            Rejection::FirstItemRequired {
                read_by: "authz.call".to_owned(),
            },
            RejectReason::InvalidArgument,
        ),
        (
            Rejection::Payload(PayloadError::TooLarge {
                size: 11,
                limit: ByteSize::from_bytes(10),
            }),
            RejectReason::PayloadTooLarge,
        ),
        (
            Rejection::Payload(PayloadError::MessageTypeMismatch {
                expected: "acme.orders.v1.CreateOrder".to_owned(),
                found: "acme.orders.v1.ShipOrder".to_owned(),
            }),
            RejectReason::InvalidArgument,
        ),
        (
            Rejection::Metadata(MetadataViolation::TooManyEntries { count: 4, max: 3 }),
            RejectReason::InvalidArgument,
        ),
        (
            Rejection::PermissionDenied(Denial::RuleNotSatisfied),
            RejectReason::PermissionDenied,
        ),
        (Rejection::TimeoutNotPositive, RejectReason::InvalidArgument),
        (
            Rejection::TimeoutUnderAMillisecond,
            RejectReason::InvalidArgument,
        ),
        (
            Rejection::WaitForResponderNegative,
            RejectReason::InvalidArgument,
        ),
        (
            Rejection::IdempotencyKeyNotAccepted,
            RejectReason::InvalidArgument,
        ),
        (
            Rejection::TargetGroupNotTargeted,
            RejectReason::InvalidArgument,
        ),
        (Rejection::TargetGroupMissing, RejectReason::InvalidArgument),
        (
            Rejection::TargetGroupInvalid(GroupNameError::Empty),
            RejectReason::InvalidArgument,
        ),
        (
            Rejection::TargetUnresolved(missing_value()),
            RejectReason::InvalidArgument,
        ),
        (
            Rejection::TargetNotAGroup(GroupNameError::Empty),
            RejectReason::InvalidArgument,
        ),
        (
            Rejection::TargetGroupMismatch {
                requested: "tenant-globex".parse().unwrap(),
            },
            RejectReason::InvalidArgument,
        ),
        (
            Rejection::ScopeUnresolved(missing_value()),
            RejectReason::InvalidArgument,
        ),
        (
            Rejection::QuotaKeyUnresolved(missing_value()),
            RejectReason::InvalidArgument,
        ),
        (
            Rejection::QuotaDefinition(QuotaDefinitionError::NamedTwice {
                quota: "per-sku".to_owned(),
            }),
            RejectReason::PolicyInvalid,
        ),
        (
            Rejection::DeadlineUnrepresentable,
            RejectReason::InvalidArgument,
        ),
    ];

    let mismatched: Vec<_> = rejections
        .iter()
        .filter(|(rejection, reason)| rejection.reason() != *reason)
        .collect();

    assert_eq!(mismatched, Vec::<&(Rejection, RejectReason)>::new());
}

#[test]
fn a_rejection_ends_the_call_rejected_and_not_executed_without_a_call_id() {
    let error = AdmissionError::from(Rejection::Payload(PayloadError::TooLarge {
        size: 11,
        limit: ByteSize::from_bytes(10),
    }));

    assert_eq!(
        error.outcome(),
        rejected(
            RejectReason::PayloadTooLarge,
            "payload is 11 bytes, over the limit of 10 bytes"
        )
    );
}

#[test]
fn an_unknown_op_and_an_op_not_exposed_on_the_listener_are_indistinguishable() {
    assert_eq!(
        AdmissionError::from(Rejection::UnknownOp).outcome(),
        AdmissionError::from(Rejection::OpNotExposed).outcome()
    );
    assert_eq!(
        AdmissionError::from(Rejection::UnknownOp).outcome(),
        rejected(RejectReason::NotFound, "unknown op")
    );
}

#[test]
fn a_permission_denied_never_tells_why_the_rule_denied() {
    let not_satisfied =
        AdmissionError::from(Rejection::PermissionDenied(Denial::RuleNotSatisfied)).outcome();
    let failed = AdmissionError::from(Rejection::PermissionDenied(Denial::EvaluationFailed(
        missing_value(),
    )))
    .outcome();

    assert_eq!(not_satisfied, failed);
    assert_eq!(
        not_satisfied,
        rejected(RejectReason::PermissionDenied, "permission denied")
    );
}

#[test]
fn a_rejected_client_token_never_tells_what_is_wrong_with_it() {
    assert_eq!(
        AdmissionError::from(Rejection::ClientTokenInvalid(
            AccessTokenError::WrongTokenType {
                found: Some("secret-type".to_owned())
            }
        ))
        .outcome(),
        rejected(
            RejectReason::Unauthenticated,
            "the client access token is not valid"
        )
    );
}

#[test]
fn expression_failures_never_reveal_identity_values() {
    let outcomes = [
        Rejection::TenantUnresolved(TenantUnresolved(missing_value())),
        Rejection::TargetUnresolved(missing_value()),
        Rejection::ScopeUnresolved(missing_value()),
        Rejection::QuotaKeyUnresolved(missing_value()),
    ]
    .map(|rejection| AdmissionError::from(rejection).outcome().detail);

    assert_eq!(
        outcomes,
        [
            "the caller's tenant could not be resolved",
            "the op's target group could not be resolved",
            "the call's dedup scope could not be resolved",
            "a quota's key could not be computed for the call",
        ]
        .map(str::to_owned)
    );
}

#[test]
fn a_target_group_mismatch_never_reveals_the_computed_group() {
    assert_eq!(
        AdmissionError::from(Rejection::TargetGroupMismatch {
            requested: "tenant-globex".parse().unwrap(),
        })
        .outcome(),
        rejected(
            RejectReason::InvalidArgument,
            "target_group tenant-globex is not the op's target group"
        )
    );
}

#[test]
fn an_uncompilable_expression_names_the_policy_field() {
    assert_eq!(
        AdmissionError::from(Rejection::ExpressionUncompilable {
            field: PolicyField::GroupSelectionTarget,
            error: CompileError::Syntax {
                message: "unexpected end".to_owned(),
            },
        })
        .outcome(),
        rejected(
            RejectReason::PolicyInvalid,
            "the op's group_selection.target does not compile under the current configuration"
        )
    );
}

#[test]
fn a_feature_not_supported_yet_is_named() {
    assert_eq!(
        AdmissionError::from(Rejection::NotYetSupported(
            UnsupportedFeature::PayloadEncryption
        ))
        .outcome(),
        rejected(
            RejectReason::Unsupported,
            "payload encryption is not supported yet"
        )
    );
}

#[test]
fn an_unexecuted_admission_ends_the_call_unavailable_without_a_call_id() {
    assert_eq!(
        AdmissionError::Unavailable.outcome(),
        Outcome {
            code: OutcomeCode::Unavailable.into(),
            executed: Executed::No.into(),
            detail: "the backend is unavailable".to_owned(),
            ..Outcome::default()
        }
    );
}

#[test]
fn a_throttled_admission_ends_the_call_throttled_with_its_retry_after_and_no_call_id() {
    assert_eq!(
        AdmissionError::Throttled {
            quota: "per-tenant".to_owned(),
            retry_after: Duration::from_millis(1500),
        }
        .outcome(),
        Outcome {
            code: OutcomeCode::Throttled.into(),
            executed: Executed::No.into(),
            detail: "the quota per-tenant is used up".to_owned(),
            retry_after: Some(prost_types::Duration {
                seconds: 1,
                nanos: 500_000_000
            }),
            ..Outcome::default()
        }
    );
}

#[test]
fn an_ambiguous_admission_ends_the_call_internal_backend_ambiguous_with_its_call_id() {
    let call_id = CallId::generate();

    assert_eq!(
        AdmissionError::BackendAmbiguous { call_id }.outcome(),
        Outcome {
            code: OutcomeCode::Internal.into(),
            executed: Executed::Unknown.into(),
            detail: "the backend did not confirm the admission; attach with the call id".to_owned(),
            detail_code: "BACKEND_AMBIGUOUS".to_owned(),
            call_id: call_id.to_string(),
            ..Outcome::default()
        }
    );
}

#[test]
fn a_contradicted_admission_ends_the_call_internal_with_its_call_id() {
    let call_id = CallId::generate();

    assert_eq!(
        AdmissionError::BackendContradicted { call_id }.outcome(),
        Outcome {
            code: OutcomeCode::Internal.into(),
            executed: Executed::Unknown.into(),
            detail: "internal error".to_owned(),
            call_id: call_id.to_string(),
            ..Outcome::default()
        }
    );
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one case per rejection, each with the text the caller gets"
)]
fn every_rejection_tells_the_caller_what_it_is() {
    let rejections = [
        (
            Rejection::ClientTokenMissing,
            "the client access token is missing",
        ),
        (
            Rejection::ClientTokenInvalid(AccessTokenError::MissingClientId),
            "the client access token is not valid",
        ),
        (Rejection::UserTokenRequired, "a user token is required"),
        (
            Rejection::UserAuthNotAccepted,
            "the listener does not accept user tokens",
        ),
        (
            Rejection::UserTokenInvalid(IssuedTokenError::MissingIssuer),
            "the user token is not valid",
        ),
        (
            Rejection::TenantUnresolved(TenantUnresolved(missing_value())),
            "the caller's tenant could not be resolved",
        ),
        (Rejection::UnknownOp, "unknown op"),
        (Rejection::OpNotExposed, "unknown op"),
        (
            Rejection::OpInvalid,
            "the op is invalid under the current configuration",
        ),
        (
            Rejection::ExpressionUncompilable {
                field: PolicyField::AuthzCall,
                error: CompileError::Syntax {
                    message: "unexpected end".to_owned(),
                },
            },
            "the op's authz.call does not compile under the current configuration",
        ),
        (
            Rejection::PolicyUnrepresentable(UnrepresentableDuration {
                field: PolicyField::ResultRetention,
                duration: ConfigDuration::MAX,
            }),
            "the op's result_retention is out of range",
        ),
        (
            Rejection::ListenerUnsupported {
                exchange_pattern: ExchangePattern::StreamRequest,
                dispatch: Dispatch::Unicast,
            },
            "the listener cannot carry the STREAM_REQUEST exchange pattern with UNICAST dispatch",
        ),
        (
            Rejection::NotYetSupported(UnsupportedFeature::PayloadEncryption),
            "payload encryption is not supported yet",
        ),
        (
            Rejection::StreamsNotListed(StreamsNotListed {
                party: Party::Caller,
                exchange_pattern: ExchangePattern::Channel,
            }),
            "the CHANNEL exchange pattern needs the caller to list the streams capability",
        ),
        (Rejection::PayloadMissing, "the call has no request payload"),
        (
            Rejection::FirstItemRequired {
                read_by: "authz.call".to_owned(),
            },
            "the header carries no first item, which the op's authz.call reads: send the first item as the header payload",
        ),
        (
            Rejection::Payload(PayloadError::TooLarge {
                size: 11,
                limit: ByteSize::from_bytes(10),
            }),
            "payload is 11 bytes, over the limit of 10 bytes",
        ),
        (
            Rejection::Metadata(MetadataViolation::EmptyKey),
            "a metadata key is empty",
        ),
        (
            Rejection::PermissionDenied(Denial::RuleNotSatisfied),
            "permission denied",
        ),
        (
            Rejection::TimeoutNotPositive,
            "the caller's timeout is not positive",
        ),
        (
            Rejection::TimeoutUnderAMillisecond,
            "the caller's timeout is under a millisecond",
        ),
        (
            Rejection::WaitForResponderNegative,
            "the caller's wait_for_responder is negative",
        ),
        (
            Rejection::IdempotencyKeyNotAccepted,
            "the op does not take an idempotency key",
        ),
        (
            Rejection::TargetGroupNotTargeted,
            "the op does not select target groups",
        ),
        (
            Rejection::TargetGroupMissing,
            "the op requires a target group",
        ),
        (
            Rejection::TargetGroupInvalid(GroupNameError::Empty),
            "group name is empty",
        ),
        (
            Rejection::TargetUnresolved(missing_value()),
            "the op's target group could not be resolved",
        ),
        (
            Rejection::TargetNotAGroup(GroupNameError::Empty),
            "group name is empty",
        ),
        (
            Rejection::TargetGroupMismatch {
                requested: "tenant-acme".parse().unwrap(),
            },
            "target_group tenant-acme is not the op's target group",
        ),
        (
            Rejection::ScopeUnresolved(missing_value()),
            "the call's dedup scope could not be resolved",
        ),
        (
            Rejection::QuotaKeyUnresolved(missing_value()),
            "a quota's key could not be computed for the call",
        ),
        (
            Rejection::QuotaDefinition(QuotaDefinitionError::LimitNotPositive {
                quota: "slots".to_owned(),
            }),
            "quota `slots` is a concurrency quota and allows no call in flight",
        ),
        (
            Rejection::DeadlineUnrepresentable,
            "the call's deadline is out of range",
        ),
    ];

    let details = rejections
        .iter()
        .map(|(rejection, _)| rejection.detail())
        .collect::<Vec<_>>();
    let expected = rejections
        .iter()
        .map(|(_, text)| (*text).to_owned())
        .collect::<Vec<_>>();

    assert_eq!(details, expected);
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one case per rejection, each with the text it logs"
)]
fn a_rejection_names_itself_in_the_log() {
    let rejections = [
        Rejection::ClientTokenMissing,
        Rejection::ClientTokenInvalid(AccessTokenError::MissingClientId),
        Rejection::UserTokenRequired,
        Rejection::UserAuthNotAccepted,
        Rejection::UserTokenInvalid(IssuedTokenError::MissingIssuer),
        Rejection::TenantUnresolved(TenantUnresolved(missing_value())),
        Rejection::UnknownOp,
        Rejection::OpNotExposed,
        Rejection::OpInvalid,
        Rejection::ExpressionUncompilable {
            field: PolicyField::AuthzCall,
            error: CompileError::Syntax {
                message: "unexpected end".to_owned(),
            },
        },
        Rejection::PolicyUnrepresentable(UnrepresentableDuration {
            field: PolicyField::ResultRetention,
            duration: ConfigDuration::MAX,
        }),
        Rejection::ListenerUnsupported {
            exchange_pattern: ExchangePattern::StreamRequest,
            dispatch: Dispatch::Unicast,
        },
        Rejection::NotYetSupported(UnsupportedFeature::PayloadEncryption),
        Rejection::StreamsNotListed(StreamsNotListed {
            party: Party::Caller,
            exchange_pattern: ExchangePattern::Channel,
        }),
        Rejection::PayloadMissing,
        Rejection::FirstItemRequired {
            read_by: "authz.call".to_owned(),
        },
        Rejection::Payload(PayloadError::TooLarge {
            size: 11,
            limit: ByteSize::from_bytes(10),
        }),
        Rejection::Metadata(MetadataViolation::EmptyKey),
        Rejection::PermissionDenied(Denial::RuleNotSatisfied),
        Rejection::TimeoutNotPositive,
        Rejection::TimeoutUnderAMillisecond,
        Rejection::WaitForResponderNegative,
        Rejection::IdempotencyKeyNotAccepted,
        Rejection::TargetGroupNotTargeted,
        Rejection::TargetGroupMissing,
        Rejection::TargetGroupInvalid(GroupNameError::Empty),
        Rejection::TargetUnresolved(missing_value()),
        Rejection::TargetNotAGroup(GroupNameError::Empty),
        Rejection::TargetGroupMismatch {
            requested: "tenant-acme".parse().unwrap(),
        },
        Rejection::ScopeUnresolved(missing_value()),
        Rejection::QuotaDefinition(QuotaDefinitionError::LimitNotPositive {
            quota: "slots".to_owned(),
        }),
        Rejection::QuotaKeyUnresolved(missing_value()),
        Rejection::DeadlineUnrepresentable,
    ];

    let displays = rejections
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>();
    let expected = vec![
        "the client access token is missing",
        "the client access token is not valid",
        "a user token is required",
        "the listener does not accept user tokens",
        "the user token is not valid",
        "the caller's tenant could not be resolved",
        "unknown op",
        "unknown op",
        "the op is invalid under the current configuration",
        "the op's authz.call does not compile under the current configuration",
        "the op's result_retention is out of range",
        "the listener cannot carry the STREAM_REQUEST exchange pattern with UNICAST dispatch",
        "payload encryption is not supported yet",
        "the CHANNEL exchange pattern needs the caller to list the streams capability",
        "the call has no request payload",
        "the header carries no first item, which the op's authz.call reads: send the first item as the header payload",
        "payload is 11 bytes, over the limit of 10 bytes",
        "a metadata key is empty",
        "permission denied",
        "the caller's timeout is not positive",
        "the caller's timeout is under a millisecond",
        "the caller's wait_for_responder is negative",
        "the op does not take an idempotency key",
        "the op does not select target groups",
        "the op requires a target group",
        "group name is empty",
        "the op's target group could not be resolved",
        "the op's target group is not a group name: group name is empty",
        "target_group tenant-acme is not the op's target group",
        "the call's dedup scope could not be resolved",
        "quota `slots` is a concurrency quota and allows no call in flight",
        "a quota's key could not be computed for the call",
        "the call's deadline is out of range",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect::<Vec<_>>();

    assert_eq!(displays, expected);
}

#[test]
fn a_key_that_is_wrong_and_a_call_nobody_can_scope_are_rejected_invalid_argument() {
    assert_eq!(
        AdmissionError::from(Rejection::IdempotencyKey(KeyError::TooLong { bytes: 300 })).outcome(),
        rejected(
            RejectReason::InvalidArgument,
            "the idempotency key is 300 bytes, over the limit of 256 bytes"
        )
    );
    assert_eq!(
        AdmissionError::from(Rejection::IdempotencyKey(KeyError::FieldMissing {
            path: "order_id".to_owned()
        }))
        .outcome(),
        rejected(
            RejectReason::InvalidArgument,
            "the idempotency key field order_id is missing or empty"
        )
    );
    assert_eq!(
        AdmissionError::from(Rejection::IdempotencyScopeAnonymous).outcome(),
        rejected(
            RejectReason::InvalidArgument,
            "the call claims an idempotency key and its caller has no identity to scope it by"
        )
    );
}

#[test]
fn a_key_held_for_another_request_is_an_idempotency_conflict_that_names_the_call_that_holds_it() {
    let original = CallId::generate();

    assert_eq!(
        AdmissionError::IdempotencyConflict { call_id: original }.outcome(),
        Outcome {
            code: OutcomeCode::IdempotencyConflict.into(),
            executed: Executed::No.into(),
            detail: "the idempotency key is held by another request".to_owned(),
            call_id: original.to_string(),
            ..Outcome::default()
        }
    );
}

#[test]
fn a_result_that_was_not_kept_is_result_expired_with_the_code_the_call_ended_with() {
    let original = CallId::generate();

    assert_eq!(
        AdmissionError::ResultExpired {
            call_id: original,
            code: OutcomeCode::Ok,
            executed: Executed::Yes,
            attempts: 2,
        }
        .outcome(),
        Outcome {
            code: OutcomeCode::ResultExpired.into(),
            executed: Executed::Yes.into(),
            detail_code: "OK".to_owned(),
            attempts: 2,
            call_id: original.to_string(),
            ..Outcome::default()
        }
    );
}

#[test]
fn a_listener_that_accepts_no_user_auth_tells_the_caller_the_code_of_the_refusal() {
    assert_eq!(
        AdmissionError::from(Rejection::UserAuthNotAccepted).outcome(),
        Outcome {
            detail_code: "USER_AUTH_NOT_ACCEPTED".to_owned(),
            ..rejected(
                RejectReason::Unauthenticated,
                "the listener does not accept user tokens"
            )
        }
    );
}

#[test]
fn a_user_token_that_is_not_valid_never_tells_the_caller_which_check_it_failed() {
    let reasons = [
        IssuedTokenError::MissingIssuer,
        IssuedTokenError::UnknownIssuer {
            issuer: "https://idp.example".to_owned(),
        },
        IssuedTokenError::MissingRequiredAttribute {
            attribute: "subject".to_owned(),
        },
        IssuedTokenError::Claims(ClaimError::Expired),
    ];

    let outcomes =
        reasons.map(|reason| AdmissionError::from(Rejection::UserTokenInvalid(reason)).outcome());

    assert_eq!(
        outcomes,
        std::array::from_fn(|_| rejected(
            RejectReason::Unauthenticated,
            "the user token is not valid"
        ))
    );
}

#[test]
fn a_user_attribute_that_cannot_be_delivered_exactly_tells_the_caller_the_code_of_the_refusal() {
    assert_eq!(
        AdmissionError::from(Rejection::UserAttributeNotRepresentable {
            attribute: "uid".to_owned()
        })
        .outcome(),
        Outcome {
            detail_code: "USER_ATTRIBUTE_NOT_REPRESENTABLE".to_owned(),
            ..rejected(
                RejectReason::InvalidArgument,
                "the user attribute `uid` is an integer that cannot be delivered to a Responder exactly"
            )
        }
    );
}

#[test]
fn a_listener_that_cannot_carry_the_pattern_tells_the_caller_the_code_of_the_refusal() {
    assert_eq!(
        AdmissionError::from(Rejection::ListenerUnsupported {
            exchange_pattern: ExchangePattern::StreamRequest,
            dispatch: Dispatch::Unicast,
        })
        .outcome(),
        Outcome {
            detail_code: "PATTERN_UNSUPPORTED".to_owned(),
            ..rejected(
                RejectReason::Unsupported,
                "the listener cannot carry the STREAM_REQUEST exchange pattern with UNICAST dispatch"
            )
        }
    );
}

#[test]
fn a_listener_that_cannot_carry_a_pattern_names_a_detail_code_and_an_unrelated_refusal_names_none()
{
    assert_eq!(
        Rejection::ListenerUnsupported {
            exchange_pattern: ExchangePattern::Channel,
            dispatch: Dispatch::Unicast,
        }
        .detail_code(),
        "PATTERN_UNSUPPORTED"
    );
    assert_eq!(
        Rejection::NotYetSupported(UnsupportedFeature::PayloadEncryption).detail_code(),
        ""
    );
    assert_eq!(Rejection::UnknownOp.detail_code(), "");
}

#[test]
fn a_bearer_refusal_names_the_header_to_a_caller_that_sends_headers_and_the_metadata_to_one_that_sends_metadata()
 {
    let refusals = [
        (
            Rejection::AuthorizationNotText,
            "the authorization metadata is not text",
            "the authorization header is not text",
        ),
        (
            Rejection::AuthorizationNotABearerToken,
            "the authorization metadata carries no bearer token",
            "the authorization header carries no bearer token",
        ),
    ];

    for (rejection, in_metadata, in_a_header) in refusals {
        let refusal = AdmissionError::from(rejection);
        assert_eq!(refusal.outcome().detail, in_metadata);
        assert_eq!(
            refusal.outcome_via(CredentialCarrier::Metadata).detail,
            in_metadata
        );
        assert_eq!(
            refusal.outcome_via(CredentialCarrier::Header).detail,
            in_a_header
        );
        assert_eq!(
            refusal.outcome_via(CredentialCarrier::Header).reject_reason,
            i32::from(RejectReason::Unauthenticated)
        );
    }
}

#[test]
fn a_refusal_that_names_no_carrier_reads_the_same_through_either() {
    let refusal = AdmissionError::from(Rejection::ClientTokenMissing);

    assert_eq!(
        refusal.outcome_via(CredentialCarrier::Header),
        refusal.outcome_via(CredentialCarrier::Metadata)
    );
    assert_eq!(
        refusal.outcome_via(CredentialCarrier::Header).detail,
        "the client access token is missing"
    );
}

#[test]
fn a_refusal_for_the_authorization_names_no_carrier_where_it_is_written_to_a_log() {
    assert_eq!(
        Rejection::AuthorizationNotText.to_string(),
        "the authorization credential is not text"
    );
    assert_eq!(
        Rejection::AuthorizationNotABearerToken.to_string(),
        "the authorization credential carries no bearer token"
    );
}
