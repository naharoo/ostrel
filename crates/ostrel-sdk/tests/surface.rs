//! What a caller sees of the sdk's public enums from outside the crate: an enum the sdk may add a variant to
//! is matched with a wildcard arm that the compiler accepts only because the enum is non-exhaustive, and an
//! enum every caller must match in full is matched without one.
#![deny(unreachable_patterns)]
use ostrel_sdk as sdk;

#[path = "surface/scan.rs"]
mod scan;

#[test]
fn interruption_is_matched_with_a_wildcard_arm() {
    type E = sdk::Interruption;
    fn read(value: Option<&E>) -> u8 {
        match value {
            None => 0,
            Some(
                E::BeforeAccepted { .. }
                | E::Reattach { .. }
                | E::DeadlinePassed
                | E::Protocol(..)
                | E::Unauthenticated { .. }
                | E::AttachUnauthenticated { .. }
                | E::InvalidRequest { .. }
                | E::UnreadableResponse { .. }
                | E::UndeclaredError { .. },
            ) => 1,
            Some(_) => 2,
        }
    }
    assert_eq!(read(None), 0);
}

#[test]
fn stream_broken_is_matched_with_a_wildcard_arm() {
    type E = sdk::StreamBroken;
    fn read(value: Option<&E>) -> u8 {
        match value {
            None => 0,
            Some(E::Rpc { .. } | E::Closed | E::Silent { .. } | E::Moved { .. }) => 1,
            Some(_) => 2,
        }
    }
    assert_eq!(read(None), 0);
}

#[test]
fn protocol_violation_is_matched_with_a_wildcard_arm() {
    type E = sdk::ProtocolViolation;
    fn read(value: Option<&E>) -> u8 {
        match value {
            None => 0,
            Some(
                E::EmptyFrame
                | E::UnexpectedFrame { .. }
                | E::BeforeAccepted { .. }
                | E::ProgressOutOfRange { .. }
                | E::BranchWithoutOutcome { .. }
                | E::BranchRepeated { .. }
                | E::BranchChanged { .. }
                | E::BranchNotInFinal { .. }
                | E::BranchDiffersFromFinal { .. }
                | E::AcceptedTwice
                | E::AcceptedAfterBranch
                | E::AttachedAnotherCall { .. }
                | E::CompletedBeforeAccepted
                | E::AcceptedNotACallId { .. }
                | E::AcceptedWithoutDeadline
                | E::AcceptedDeadlineNotATime
                | E::FinalWithoutOutcome
                | E::AppErrorWithoutError
                | E::OutcomeUnreadable
                | E::StatusCallNotACallId { .. }
                | E::StatusOpNotAnOpId { .. }
                | E::StatusDeadlineNotATime
                | E::StatusStateUnreadable,
            ) => 1,
            Some(_) => 2,
        }
    }
    assert_eq!(read(None), 0);
}

#[test]
fn server_frame_kind_is_matched_with_a_wildcard_arm() {
    type E = sdk::ServerFrameKind;
    fn read(value: Option<&E>) -> u8 {
        match value {
            None => 0,
            Some(
                E::Accepted
                | E::Item
                | E::Credits
                | E::Progress
                | E::Branch
                | E::Final
                | E::Moved
                | E::Keepalive,
            ) => 1,
            Some(_) => 2,
        }
    }
    assert_eq!(read(None), 0);
}

#[test]
fn client_error_is_matched_with_a_wildcard_arm() {
    type E = sdk::ClientError;
    fn read(value: Option<&E>) -> u8 {
        match value {
            None => 0,
            Some(E::Config(..) | E::Connect(..) | E::Token(..)) => 1,
            Some(_) => 2,
        }
    }
    assert_eq!(read(None), 0);
}

#[test]
fn status_read_is_matched_with_a_wildcard_arm() {
    type E = sdk::StatusRead;
    fn read(value: Option<&E>) -> u8 {
        match value {
            None => 0,
            Some(E::StateOnly | E::WithResult) => 1,
            Some(_) => 2,
        }
    }
    assert_eq!(read(None), 0);
}

#[test]
fn config_error_is_matched_with_a_wildcard_arm() {
    type E = sdk::ConfigError;
    fn read(value: Option<&E>) -> u8 {
        match value {
            None => 0,
            Some(
                E::EndpointMissing
                | E::Empty { .. }
                | E::NotUnicode { .. }
                | E::MalformedEndpoint { .. }
                | E::MalformedClientId { .. }
                | E::UnknownAuthMethod(..)
                | E::NoAuthMethod { .. }
                | E::PrivateKeyJwtUnsupported
                | E::ClientIdMissing
                | E::ClientSecretMissing,
            ) => 1,
            Some(_) => 2,
        }
    }
    assert_eq!(read(None), 0);
}

#[test]
fn auth_method_is_matched_with_a_wildcard_arm() {
    type E = sdk::AuthMethod;
    fn read(value: Option<&E>) -> u8 {
        match value {
            None => 0,
            Some(E::Federation | E::ClientSecret | E::PrivateKeyJwt) => 1,
            Some(_) => 2,
        }
    }
    assert_eq!(read(None), 0);
}

#[test]
fn credentials_is_matched_with_a_wildcard_arm() {
    type E = sdk::Credentials;
    fn read(value: Option<&E>) -> u8 {
        match value {
            None => 0,
            Some(E::Federation { .. } | E::ClientSecret { .. }) => 1,
            Some(_) => 2,
        }
    }
    assert_eq!(read(None), 0);
}

#[test]
fn client_id_error_is_matched_with_a_wildcard_arm() {
    type E = sdk::ClientIdError;
    fn read(value: Option<&E>) -> u8 {
        match value {
            None => 0,
            Some(E::Empty | E::ContainsWhitespace) => 1,
            Some(_) => 2,
        }
    }
    assert_eq!(read(None), 0);
}

#[test]
fn client_secret_error_is_matched_with_a_wildcard_arm() {
    type E = sdk::ClientSecretError;
    fn read(value: Option<&E>) -> u8 {
        match value {
            None => 0,
            Some(E::Empty) => 1,
            Some(_) => 2,
        }
    }
    assert_eq!(read(None), 0);
}

#[test]
fn endpoint_error_is_matched_with_a_wildcard_arm() {
    type E = sdk::EndpointError;
    fn read(value: Option<&E>) -> u8 {
        match value {
            None => 0,
            Some(
                E::Empty
                | E::Malformed
                | E::SchemeMissing
                | E::SchemeUnknown { .. }
                | E::HostMissing,
            ) => 1,
            Some(_) => 2,
        }
    }
    assert_eq!(read(None), 0);
}

#[test]
fn token_error_is_matched_with_a_wildcard_arm() {
    type E = sdk::TokenError;
    fn read(value: Option<&E>) -> u8 {
        match value {
            None => 0,
            Some(
                E::AssertionUnreadable { .. }
                | E::AssertionNotText { .. }
                | E::AssertionEmpty { .. }
                | E::EndpointUnreachable { .. }
                | E::Refused { .. }
                | E::UnexpectedStatus { .. }
                | E::Malformed(..),
            ) => 1,
            Some(_) => 2,
        }
    }
    assert_eq!(read(None), 0);
}

#[test]
fn malformed_token_response_is_matched_with_a_wildcard_arm() {
    type E = sdk::token::MalformedTokenResponse;
    fn read(value: Option<&E>) -> u8 {
        match value {
            None => 0,
            Some(
                E::Unreadable
                | E::NoAccessToken
                | E::EmptyAccessToken
                | E::NoLifetime
                | E::ZeroLifetime,
            ) => 1,
            Some(_) => 2,
        }
    }
    assert_eq!(read(None), 0);
}

#[test]
fn connect_error_is_matched_with_a_wildcard_arm() {
    type E = sdk::ConnectError;
    fn read(value: Option<&E>) -> u8 {
        match value {
            None => 0,
            Some(
                E::EndpointUnusable { .. }
                | E::AuthorityUnreadable { .. }
                | E::AuthorityUnusable { .. },
            ) => 1,
            Some(_) => 2,
        }
    }
    assert_eq!(read(None), 0);
}

#[test]
fn rpc_failed_is_matched_with_a_wildcard_arm() {
    type E = sdk::RpcFailed;
    fn read(value: Option<&E>) -> u8 {
        match value {
            None => 0,
            Some(E::Refused { .. } | E::NoToken(..) | E::Violated(..)) => 1,
            Some(_) => 2,
        }
    }
    assert_eq!(read(None), 0);
}

#[test]
fn call_timeout_error_is_matched_with_a_wildcard_arm() {
    type E = sdk::CallTimeoutError;
    fn read(value: Option<&E>) -> u8 {
        match value {
            None => 0,
            Some(E::NotPositive | E::NotADuration) => 1,
            Some(_) => 2,
        }
    }
    assert_eq!(read(None), 0);
}

#[test]
fn user_token_error_is_matched_with_a_wildcard_arm() {
    type E = sdk::UserTokenError;
    fn read(value: Option<&E>) -> u8 {
        match value {
            None => 0,
            Some(E::Empty | E::ContainsWhitespace) => 1,
            Some(_) => 2,
        }
    }
    assert_eq!(read(None), 0);
}

#[test]
fn metadata_name_error_is_matched_with_a_wildcard_arm() {
    type E = sdk::MetadataNameError;
    fn read(value: Option<&E>) -> u8 {
        match value {
            None => 0,
            Some(E::Empty | E::NotLowercase | E::IllegalCharacter { .. } | E::Reserved) => 1,
            Some(_) => 2,
        }
    }
    assert_eq!(read(None), 0);
}

#[test]
fn cancel_reason_error_is_matched_with_a_wildcard_arm() {
    type E = sdk::CancelReasonError;
    fn read(value: Option<&E>) -> u8 {
        match value {
            None => 0,
            Some(E::TooLong { .. }) => 1,
            Some(_) => 2,
        }
    }
    assert_eq!(read(None), 0);
}

#[test]
fn serve_error_is_matched_with_a_wildcard_arm() {
    type E = sdk::ServeError;
    fn read(value: Option<&E>) -> u8 {
        match value {
            None => 0,
            Some(
                E::Registration(..)
                | E::NoToken(..)
                | E::Refused { .. }
                | E::RegistrationRefused { .. }
                | E::OneRegistrationRefused { .. }
                | E::Violated(..)
                | E::StoppedBeforeReady,
            ) => 1,
            Some(_) => 2,
        }
    }
    assert_eq!(read(None), 0);
}

#[test]
fn handled_is_matched_with_a_wildcard_arm() {
    type E = sdk::Handled;
    fn read(value: Option<&E>) -> u8 {
        match value {
            None => 0,
            Some(E::Response(..) | E::Declared(..) | E::Undeclared { .. } | E::Cancelled) => 1,
            Some(_) => 2,
        }
    }
    assert_eq!(read(None), 0);
}

#[test]
fn handlers_error_is_matched_with_a_wildcard_arm() {
    type E = sdk::HandlersError;
    fn read(value: Option<&E>) -> u8 {
        match value {
            None => 0,
            Some(
                E::OpUnreadable { .. }
                | E::ContentHashUnreadable { .. }
                | E::NoHandlers
                | E::OpHandledTwice { .. }
                | E::DifferentContracts { .. },
            ) => 1,
            Some(_) => 2,
        }
    }
    assert_eq!(read(None), 0);
}

#[test]
fn registration_error_is_matched_with_a_wildcard_arm() {
    type E = sdk::RegistrationError;
    fn read(value: Option<&E>) -> u8 {
        match value {
            None => 0,
            Some(
                E::InRegistration { .. }
                | E::GroupMissing
                | E::Group { .. }
                | E::CapacityMissing
                | E::Capacity(..)
                | E::OpsEmpty
                | E::OpUnreadable { .. }
                | E::OpNotHandled { .. }
                | E::OpListedTwice { .. }
                | E::Labels(..)
                | E::RegistrationRepeated { .. }
                | E::OpsOfTwoContracts { .. },
            ) => 1,
            Some(_) => 2,
        }
    }
    assert_eq!(read(None), 0);
}

#[test]
fn instance_labels_error_is_matched_with_a_wildcard_arm() {
    type E = sdk::InstanceLabelsError;
    fn read(value: Option<&E>) -> u8 {
        match value {
            None => 0,
            Some(
                E::TooMany { .. } | E::EmptyName | E::TooLong { .. } | E::DeclaredTwice { .. },
            ) => 1,
            Some(_) => 2,
        }
    }
    assert_eq!(read(None), 0);
}

#[test]
fn capacity_error_is_matched_with_a_wildcard_arm() {
    type E = sdk::responder::credits::CapacityError;
    fn read(value: Option<&E>) -> u8 {
        match value {
            None => 0,
            Some(E::Zero) => 1,
            Some(_) => 2,
        }
    }
    assert_eq!(read(None), 0);
}

#[test]
fn credits_error_is_matched_with_a_wildcard_arm() {
    type E = sdk::responder::credits::CreditsError;
    fn read(value: Option<&E>) -> u8 {
        match value {
            None => 0,
            Some(E::Unrequested) => 1,
            Some(_) => 2,
        }
    }
    assert_eq!(read(None), 0);
}

#[test]
fn cancelled_is_matched_with_a_wildcard_arm() {
    type E = sdk::Cancelled;
    fn read(value: Option<&E>) -> u8 {
        match value {
            None => 0,
            Some(E::Requested { .. } | E::DeadlinePassed | E::Gone | E::DrainTimeout) => 1,
            Some(_) => 2,
        }
    }
    assert_eq!(read(None), 0);
}

#[test]
fn progress_error_is_matched_with_a_wildcard_arm() {
    type E = sdk::ProgressError;
    fn read(value: Option<&E>) -> u8 {
        match value {
            None => 0,
            Some(E::PercentOver100 { .. } | E::MessageTooLong { .. }) => 1,
            Some(_) => 2,
        }
    }
    assert_eq!(read(None), 0);
}

#[test]
fn session_violation_is_matched_with_a_wildcard_arm() {
    type E = sdk::SessionViolation;
    fn read(value: Option<&E>) -> u8 {
        match value {
            None => 0,
            Some(
                E::EmptyFrame
                | E::FirstFrameNotWelcome { .. }
                | E::WelcomeTwice
                | E::WelcomeWithoutSessionId
                | E::WelcomeHeartbeatInterval
                | E::WelcomeLeaseTtl
                | E::NoAttempt
                | E::AttemptUnreadable { .. }
                | E::RegIdUnreadable { .. }
                | E::AttemptStateUnreadable
                | E::UnexpectedFrame { .. }
                | E::Credits(..),
            ) => 1,
            Some(_) => 2,
        }
    }
    assert_eq!(read(None), 0);
}

#[test]
fn rpc_code_is_matched_with_a_wildcard_arm() {
    type E = sdk::RpcCode;
    fn read(value: Option<&E>) -> u8 {
        match value {
            None => 0,
            Some(
                E::Ok
                | E::Cancelled
                | E::Unknown
                | E::InvalidArgument
                | E::DeadlineExceeded
                | E::NotFound
                | E::AlreadyExists
                | E::PermissionDenied
                | E::ResourceExhausted
                | E::FailedPrecondition
                | E::Aborted
                | E::OutOfRange
                | E::Unimplemented
                | E::Internal
                | E::Unavailable
                | E::DataLoss
                | E::Unauthenticated,
            ) => 1,
            Some(_) => 2,
        }
    }
    assert_eq!(read(None), 0);
}

#[test]
fn completion_is_matched_in_full_without_a_wildcard_arm() {
    type E = sdk::Completion;
    fn read(value: Option<&E>) -> u8 {
        match value {
            None => 0,
            Some(E::Response(..) | E::Declared(..) | E::Failed(..)) => 1,
        }
    }
    assert_eq!(read(None), 0);
}

#[test]
fn call_error_is_matched_in_full_without_a_wildcard_arm() {
    type E = sdk::CallError<()>;
    fn read(value: Option<&E>) -> u8 {
        match value {
            None => 0,
            Some(E::App(..) | E::Ostrel(..)) => 1,
        }
    }
    assert_eq!(read(None), 0);
}

#[test]
fn attachment_is_matched_in_full_without_a_wildcard_arm() {
    type E = sdk::Attachment;
    fn read(value: Option<&E>) -> u8 {
        match value {
            None => 0,
            Some(E::Running(..) | E::Ended(..)) => 1,
        }
    }
    assert_eq!(read(None), 0);
}

#[test]
fn broadcast_attachment_is_matched_in_full_without_a_wildcard_arm() {
    type E = sdk::BroadcastAttachment;
    fn read(value: Option<&E>) -> u8 {
        match value {
            None => 0,
            Some(E::Running(..) | E::Ended(..)) => 1,
        }
    }
    assert_eq!(read(None), 0);
}

fn sdk_source(path: &str) -> std::io::Result<String> {
    std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src")
            .join(path),
    )
}

#[test]
fn the_modules_that_speak_the_transport_are_crate_private() -> std::io::Result<()> {
    let lib = sdk_source("lib.rs")?;
    let public_modules: Vec<&str> = lib
        .lines()
        .filter_map(|line| line.trim().strip_prefix("pub mod "))
        .map(|rest| rest.trim_end_matches(';'))
        .collect();
    for private in ["conversation", "gateway", "transport", "resubmission"] {
        assert!(
            !public_modules.contains(&private),
            "the module {private} speaks the transport and is crate-private, the public modules are {public_modules:?}"
        );
    }
    Ok(())
}

#[test]
fn no_public_item_of_the_sdk_names_a_foreign_type() -> std::io::Result<()> {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");

    let leaks = scan::leaks_under(&src)?;

    assert_eq!(leaks, Vec::<scan::Leak>::new());
    Ok(())
}

#[test]
fn the_types_that_were_foreign_are_the_sdks_own_in_every_signature_that_names_them() {
    let _: fn(&sdk::Identity) -> Option<&sdk::Attributes> = sdk::Identity::attributes;
    let _: for<'a> fn(&'a sdk::Attributes, &str) -> Option<&'a sdk::AttributeValue> =
        sdk::Attributes::get;
    let _: fn(&sdk::AttributeValue) -> Option<&str> = sdk::AttributeValue::as_str;
    let _: fn(&sdk::AttributeValue) -> Option<f64> = sdk::AttributeValue::as_number;
    let _: fn(&sdk::AttributeValue) -> Option<bool> = sdk::AttributeValue::as_bool;
    let _: fn(&sdk::AttributeValue) -> Option<&[sdk::AttributeValue]> =
        sdk::AttributeValue::as_list;
    let _: fn(&sdk::AttributeValue) -> Option<&sdk::Attributes> = sdk::AttributeValue::as_map;
    let _: fn(&sdk::Failure) -> sdk::OutcomeCode = sdk::Failure::code;
    let _: fn(&sdk::Failure) -> sdk::Executed = sdk::Failure::executed;
    let _: fn(&sdk::Failure) -> sdk::RejectReason = sdk::Failure::reject_reason;
    let _: fn(&sdk::DeclaredError) -> sdk::Executed = sdk::DeclaredError::executed;
    let _: fn(&sdk::Declared<()>) -> sdk::Executed = sdk::Declared::<()>::executed;
    let _: fn(&sdk::CallSnapshot) -> sdk::CallState = sdk::CallSnapshot::state;
    let _: fn(sdk::OutcomeCode) -> &'static str = sdk::OutcomeCode::as_str_name;
    let _: fn(sdk::Executed) -> &'static str = sdk::Executed::as_str_name;
    let _: fn(sdk::RejectReason) -> &'static str = sdk::RejectReason::as_str_name;
    let _: fn(sdk::CallState) -> &'static str = sdk::CallState::as_str_name;
}

#[test]
fn outcome_code_is_matched_with_a_wildcard_arm() {
    type E = sdk::OutcomeCode;
    fn read(value: Option<&E>) -> u8 {
        match value {
            None => 0,
            Some(
                E::Ok
                | E::AppError
                | E::Rejected
                | E::Throttled
                | E::Overloaded
                | E::NoResponders
                | E::Unavailable
                | E::ResponderLost
                | E::ResponderFailed
                | E::DeadlineExceeded
                | E::Cancelled
                | E::StreamInterrupted
                | E::Incomplete
                | E::IdempotencyConflict
                | E::ResultExpired
                | E::Internal,
            ) => 1,
            Some(_) => 2,
        }
    }
    assert_eq!(read(None), 0);
}

#[test]
fn reject_reason_is_matched_with_a_wildcard_arm() {
    type E = sdk::RejectReason;
    fn read(value: Option<&E>) -> u8 {
        match value {
            None => 0,
            Some(
                E::Unspecified
                | E::Unauthenticated
                | E::PermissionDenied
                | E::InvalidArgument
                | E::NotFound
                | E::PayloadTooLarge
                | E::Unsupported
                | E::PolicyInvalid
                | E::IncompatibleContract
                | E::SdkUnsupported,
            ) => 1,
            Some(_) => 2,
        }
    }
    assert_eq!(read(None), 0);
}

#[test]
fn call_state_is_matched_with_a_wildcard_arm() {
    type E = sdk::CallState;
    fn read(value: Option<&E>) -> u8 {
        match value {
            None => 0,
            Some(E::Admitted | E::Waiting | E::Queued | E::Running | E::Backoff | E::Completed) => {
                1
            }
            Some(_) => 2,
        }
    }
    assert_eq!(read(None), 0);
}

#[test]
fn executed_is_matched_in_full_without_a_wildcard_arm() {
    type E = sdk::Executed;
    fn read(value: Option<&E>) -> u8 {
        match value {
            None => 0,
            Some(E::Unspecified | E::No | E::Yes | E::Unknown) => 1,
        }
    }
    assert_eq!(read(None), 0);
}

#[test]
fn attribute_value_is_matched_in_full_without_a_wildcard_arm() {
    type E = sdk::AttributeValue;
    fn read(value: Option<&E>) -> u8 {
        match value {
            None => 0,
            Some(
                E::Null | E::Bool(..) | E::Number(..) | E::String(..) | E::List(..) | E::Map(..),
            ) => 1,
        }
    }
    assert_eq!(read(None), 0);
}
