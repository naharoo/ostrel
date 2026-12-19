//! The result a responder reports for an attempt, checked against the contract the call snapshotted.

use bytes::Bytes;
use ostrel_backend::types::{AppErrorBlob, AttemptResult};
use ostrel_config::ByteSize;
use ostrel_gateway_proto::detail_code::{INVALID_RESPONSE, UNDECLARED_ERROR};
use ostrel_gateway_proto::ostrel::gateway::v1::AppError;
use ostrel_registry::schema_validation::{PayloadError, PayloadSchema};
use prost::Message as _;
use prost_reflect::{DescriptorPool, DynamicMessage};

use super::detail::sanitized_detail;

/// What a responder reported for one of its attempts, as its `Result` frame carries it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReportedResult {
    /// The handler's encoded response.
    Response(Vec<u8>),
    /// A declared error the handler returned.
    AppError {
        /// The fully-qualified name of the declared error's message type.
        r#type: String,
        payload: Vec<u8>,
        retryable: bool,
        message: String,
    },
    /// The handler threw, crashed or ran past the responder's drain timeout.
    Failure { detail: String, detail_code: String },
    /// The responder acknowledged a cancel.
    Cancelled,
}

/// A report that carries a payload the call's contract has to admit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PayloadResult {
    Response(Vec<u8>),
    AppError {
        r#type: String,
        payload: Vec<u8>,
        retryable: bool,
        message: String,
    },
}

/// A report that carries no payload, so no contract says whether it is valid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PayloadlessResult {
    Failure { detail: String, detail_code: String },
    Cancelled,
}

/// A report sorted by whether checking it needs the contract the call snapshotted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckableResult {
    AgainstContract(PayloadResult),
    /// A failure and a cancel acknowledgement carry no payload, so a stopping attempt can always end, even on
    /// a node that no longer holds the call's contract.
    OnItsOwn(PayloadlessResult),
}

impl ReportedResult {
    pub fn checkable(self) -> CheckableResult {
        match self {
            Self::Response(payload) => {
                CheckableResult::AgainstContract(PayloadResult::Response(payload))
            }
            Self::AppError {
                r#type,
                payload,
                retryable,
                message,
            } => CheckableResult::AgainstContract(PayloadResult::AppError {
                r#type,
                payload,
                retryable,
                message,
            }),
            Self::Failure {
                detail,
                detail_code,
            } => CheckableResult::OnItsOwn(PayloadlessResult::Failure {
                detail,
                detail_code,
            }),
            Self::Cancelled => CheckableResult::OnItsOwn(PayloadlessResult::Cancelled),
        }
    }
}

/// The result of a report that carries no payload.
pub fn unchecked_result(reported: PayloadlessResult) -> AttemptResult {
    match reported {
        PayloadlessResult::Failure {
            detail,
            detail_code,
        } => failed(&detail, &detail_code),
        PayloadlessResult::Cancelled => AttemptResult::Cancelled,
    }
}

/// What a result is checked against: the response schema and descriptor pool of the revision the call
/// snapshotted, with the declared errors and the response size limit of its policy snapshot.
pub struct ResultSchema<'a> {
    pub response: &'a PayloadSchema,
    pub pool: &'a DescriptorPool,
    /// The message type names of the op's declared errors.
    pub declared_errors: &'a [String],
    pub max_response_bytes: ByteSize,
}

/// The result as the Backend records it. A payload the contract does not admit does not reject the frame: it
/// ends the attempt `RESPONDER_FAILED` with the detail code that says which rule it broke.
pub fn validated_result(reported: PayloadResult, schema: &ResultSchema<'_>) -> AttemptResult {
    match reported {
        PayloadResult::Response(payload) => match schema
            .response
            .validate(&payload, schema.max_response_bytes)
        {
            Ok(_valid) => AttemptResult::Ok {
                result: Bytes::from(payload),
            },
            Err(error) => failed(&error.to_string(), INVALID_RESPONSE),
        },
        PayloadResult::AppError {
            r#type,
            payload,
            retryable,
            message,
        } => declared_error(schema, r#type, payload, retryable, &message),
    }
}

/// An application error the op declares and whose payload fits the response limit and decodes as its type, else the failure it becomes.
fn declared_error(
    schema: &ResultSchema<'_>,
    r#type: String,
    payload: Vec<u8>,
    retryable: bool,
    message: &str,
) -> AttemptResult {
    if !schema.declared_errors.contains(&r#type) {
        return failed(
            &format!("the op does not declare the error type {type}"),
            UNDECLARED_ERROR,
        );
    }
    let size = u64::try_from(payload.len()).unwrap_or(u64::MAX);
    if size > schema.max_response_bytes.bytes() {
        let too_large = PayloadError::TooLarge {
            size,
            limit: schema.max_response_bytes,
        };
        return failed(&too_large.to_string(), INVALID_RESPONSE);
    }
    let decodes = schema
        .pool
        .get_message_by_name(&r#type)
        .is_some_and(|descriptor| DynamicMessage::decode(descriptor, payload.as_slice()).is_ok());
    if !decodes {
        return failed(
            &format!("the error payload does not decode as {type}"),
            INVALID_RESPONSE,
        );
    }
    let error = AppError {
        r#type,
        payload,
        retryable,
        message: sanitized_detail(message),
    };
    AttemptResult::AppError {
        err: AppErrorBlob(Bytes::from(error.encode_to_vec())),
        retryable,
    }
}

fn failed(detail: &str, detail_code: &str) -> AttemptResult {
    AttemptResult::Failed {
        detail: sanitized_detail(detail),
        detail_code: sanitized_detail(detail_code),
    }
}

#[cfg(test)]
#[path = "result_test.rs"]
mod result_test;
