use bytes::Bytes;
use ostrel_config::ByteSize;
use ostrel_gateway_proto::ostrel::gateway::v1::AppError;
use ostrel_registry::schema_validation::PayloadSchema;
use prost_reflect::{DescriptorPool, DynamicMessage, Value};

use super::*;
use crate::responders::detail::MAX_DETAIL_BYTES;
use crate::test_support::{SERVED_CONTRACT, orders_revision};

const OUT_OF_STOCK: &str = "acme.orders.v1.OutOfStock";
const ORDER: &str = "acme.orders.v1.Order";

/// The descriptor pool of the revision a call snapshotted.
fn pool() -> DescriptorPool {
    DescriptorPool::decode(orders_revision(SERVED_CONTRACT, 1).descriptor_set.as_ref())
        .expect("the test descriptor set decodes")
}

fn response_schema(pool: &DescriptorPool) -> PayloadSchema {
    PayloadSchema::new(pool.get_message_by_name(ORDER).expect("Order is declared"))
        .expect("Order carries no unenforceable rule")
}

/// An encoded message of `type_name` with its `field` set to `text`.
fn encoded(pool: &DescriptorPool, type_name: &str, field: &str, text: &str) -> Vec<u8> {
    let descriptor = pool
        .get_message_by_name(type_name)
        .expect("the test message is declared");
    let mut message = DynamicMessage::new(descriptor);
    message.set_field_by_name(field, Value::String(text.to_owned()));
    message.encode_to_vec()
}

/// A result validated against `Create`'s response and its one declared error.
fn validated(reported: ReportedResult) -> AttemptResult {
    let pool = pool();
    let response = response_schema(&pool);
    checked(
        reported,
        &ResultSchema {
            response: &response,
            pool: &pool,
            declared_errors: &[OUT_OF_STOCK.to_owned()],
            max_response_bytes: ByteSize::from_kib(1),
        },
    )
}

/// `reported` checked against `schema`, whether or not it carries a payload.
fn checked(reported: ReportedResult, schema: &ResultSchema<'_>) -> AttemptResult {
    match reported.checkable() {
        CheckableResult::AgainstContract(with_payload) => validated_result(with_payload, schema),
        CheckableResult::OnItsOwn(payloadless) => unchecked_result(payloadless),
    }
}

#[test]
fn a_response_that_validates_is_recorded_exactly_as_the_responder_sent_it() {
    let pool = pool();
    let payload = encoded(&pool, ORDER, "id", "o-1");

    let result = validated(ReportedResult::Response(payload.clone()));

    assert_eq!(
        result,
        AttemptResult::Ok {
            result: Bytes::from(payload)
        }
    );
}

#[test]
fn a_response_that_does_not_decode_ends_the_attempt_invalid_response() {
    let result = validated(ReportedResult::Response(vec![0xff, 0xff, 0xff]));

    assert_eq!(
        result,
        AttemptResult::Failed {
            detail: "payload does not decode: failed to decode Protobuf message: invalid varint"
                .to_owned(),
            detail_code: INVALID_RESPONSE.to_owned(),
        }
    );
}

#[test]
fn a_response_over_the_ops_size_limit_ends_the_attempt_invalid_response() {
    let pool = pool();
    let response = response_schema(&pool);
    let payload = encoded(&pool, ORDER, "id", &"o".repeat(64));

    let result = checked(
        ReportedResult::Response(payload),
        &ResultSchema {
            response: &response,
            pool: &pool,
            declared_errors: &[],
            max_response_bytes: ByteSize::from_bytes(8),
        },
    );

    assert_eq!(
        result,
        AttemptResult::Failed {
            detail: "payload is 66 bytes, over the limit of 8 bytes".to_owned(),
            detail_code: INVALID_RESPONSE.to_owned(),
        }
    );
}

#[test]
fn a_declared_error_is_recorded_as_the_attempts_application_error() {
    let pool = pool();
    let payload = encoded(&pool, OUT_OF_STOCK, "sku", "A-1");

    let result = validated(ReportedResult::AppError {
        r#type: OUT_OF_STOCK.to_owned(),
        payload: payload.clone(),
        retryable: false,
        message: "no stock left".to_owned(),
    });

    let AttemptResult::AppError { err, retryable } = &result else {
        panic!("a declared error is an application error, not {result:?}");
    };
    assert!(!retryable);
    assert_eq!(
        err.app_error(false).expect("the blob holds an AppError"),
        AppError {
            r#type: OUT_OF_STOCK.to_owned(),
            payload,
            retryable: false,
            message: "no stock left".to_owned(),
        }
    );
}

/// `payload` as a declared error, checked with a response limit of `limit` bytes.
fn declared_error_under(payload: Vec<u8>, limit: u64) -> AttemptResult {
    let pool = pool();
    let response = response_schema(&pool);
    checked(
        ReportedResult::AppError {
            r#type: OUT_OF_STOCK.to_owned(),
            payload,
            retryable: false,
            message: "no stock left".to_owned(),
        },
        &ResultSchema {
            response: &response,
            pool: &pool,
            declared_errors: &[OUT_OF_STOCK.to_owned()],
            max_response_bytes: ByteSize::from_bytes(limit),
        },
    )
}

#[test]
fn a_declared_error_whose_payload_is_exactly_the_response_limit_is_recorded() {
    let payload = encoded(&pool(), OUT_OF_STOCK, "sku", &"s".repeat(30));
    let limit = payload.len() as u64;

    let result = declared_error_under(payload, limit);

    assert!(
        matches!(result, AttemptResult::AppError { .. }),
        "a payload at the limit is recorded, not {result:?}"
    );
}

#[test]
fn a_declared_error_whose_payload_is_one_byte_over_the_response_limit_ends_the_attempt_invalid_response()
 {
    let payload = encoded(&pool(), OUT_OF_STOCK, "sku", &"s".repeat(30));
    let limit = payload.len() as u64 - 1;

    let result = declared_error_under(payload, limit);

    assert_eq!(
        result,
        AttemptResult::Failed {
            detail: "payload is 32 bytes, over the limit of 31 bytes".to_owned(),
            detail_code: INVALID_RESPONSE.to_owned(),
        }
    );
}

#[test]
fn a_retryable_declared_error_keeps_the_flag_the_responder_set() {
    let pool = pool();
    let payload = encoded(&pool, OUT_OF_STOCK, "sku", "A-1");

    let result = validated(ReportedResult::AppError {
        r#type: OUT_OF_STOCK.to_owned(),
        payload,
        retryable: true,
        message: String::new(),
    });

    let AttemptResult::AppError { err, retryable } = &result else {
        panic!("a declared error is an application error, not {result:?}");
    };
    assert!(retryable);
    assert!(
        err.app_error(true)
            .expect("the blob holds an AppError")
            .retryable
    );
}

#[test]
fn an_error_the_contract_does_not_declare_ends_the_attempt_undeclared_error() {
    let pool = pool();
    let payload = encoded(&pool, ORDER, "id", "o-1");

    let result = validated(ReportedResult::AppError {
        r#type: ORDER.to_owned(),
        payload,
        retryable: false,
        message: String::new(),
    });

    assert_eq!(
        result,
        AttemptResult::Failed {
            detail: format!("the op does not declare the error type {ORDER}"),
            detail_code: UNDECLARED_ERROR.to_owned(),
        }
    );
}

#[test]
fn a_declared_error_whose_payload_does_not_decode_ends_the_attempt_invalid_response() {
    let result = validated(ReportedResult::AppError {
        r#type: OUT_OF_STOCK.to_owned(),
        payload: vec![0xff, 0xff, 0xff],
        retryable: false,
        message: String::new(),
    });

    assert_eq!(
        result,
        AttemptResult::Failed {
            detail: format!("the error payload does not decode as {OUT_OF_STOCK}"),
            detail_code: INVALID_RESPONSE.to_owned(),
        }
    );
}

#[test]
fn a_declared_error_whose_type_the_revision_lacks_ends_the_attempt_invalid_response() {
    let pool = pool();
    let response = response_schema(&pool);
    let missing = "acme.orders.v1.Vanished";

    let result = checked(
        ReportedResult::AppError {
            r#type: missing.to_owned(),
            payload: Vec::new(),
            retryable: false,
            message: String::new(),
        },
        &ResultSchema {
            response: &response,
            pool: &pool,
            declared_errors: &[missing.to_owned()],
            max_response_bytes: ByteSize::from_kib(1),
        },
    );

    assert_eq!(
        result,
        AttemptResult::Failed {
            detail: format!("the error payload does not decode as {missing}"),
            detail_code: INVALID_RESPONSE.to_owned(),
        }
    );
}

#[test]
fn the_message_of_a_declared_error_is_sanitized() {
    let pool = pool();
    let payload = encoded(&pool, OUT_OF_STOCK, "sku", "A-1");

    let result = validated(ReportedResult::AppError {
        r#type: OUT_OF_STOCK.to_owned(),
        payload,
        retryable: false,
        message: format!("no stock\nleft{}", "!".repeat(MAX_DETAIL_BYTES)),
    });

    let AttemptResult::AppError { err, .. } = &result else {
        panic!("a declared error is an application error, not {result:?}");
    };
    let message = err
        .app_error(false)
        .expect("the blob holds an AppError")
        .message;
    assert_eq!(message.len(), MAX_DETAIL_BYTES);
    assert!(
        message.starts_with("no stockleft!"),
        "the line break is removed and the rest cut: {message:?}"
    );
}

#[test]
fn a_handler_failure_keeps_its_detail_code_and_its_sanitized_detail() {
    let result = validated(ReportedResult::Failure {
        detail: "Error: boom\n  at Orders.create".to_owned(),
        detail_code: "HANDLER_PANICKED".to_owned(),
    });

    assert_eq!(
        result,
        AttemptResult::Failed {
            detail: "Error: boom  at Orders.create".to_owned(),
            detail_code: "HANDLER_PANICKED".to_owned(),
        }
    );
}

#[test]
fn the_detail_code_of_a_handler_failure_is_sanitized_too() {
    let result = validated(ReportedResult::Failure {
        detail: String::new(),
        detail_code: format!("DRAIN\u{0}_{}", "X".repeat(MAX_DETAIL_BYTES)),
    });

    let AttemptResult::Failed { detail_code, .. } = &result else {
        panic!("a handler failure fails its attempt, not {result:?}");
    };
    assert_eq!(detail_code.len(), MAX_DETAIL_BYTES);
    assert!(detail_code.starts_with("DRAIN_X"), "{detail_code:?}");
}

#[test]
fn an_acknowledged_cancel_is_recorded_as_one() {
    assert_eq!(
        validated(ReportedResult::Cancelled),
        AttemptResult::Cancelled
    );
}
