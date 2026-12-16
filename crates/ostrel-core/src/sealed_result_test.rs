use bytes::Bytes;
use ostrel_backend::types::{AppErrorBlob, AttemptResult};
use ostrel_proto::detail_code::INVALID_RESPONSE;

use super::*;
use crate::test_seal::seal_rig;

fn home(encrypt_payloads: bool) -> ResultHome {
    ResultHome {
        op_id: "acme.orders.v1.Orders/Create".to_owned(),
        tenant: "acme".to_owned(),
        encrypt_payloads,
    }
}

#[tokio::test]
async fn a_declared_error_the_blob_cannot_decode_to_is_a_failure_and_never_recorded_in_the_clear() {
    let rig = seal_rig();

    let sealed = seal_result(
        &rig.seal,
        &home(true),
        "call-1",
        AttemptResult::AppError {
            err: AppErrorBlob(Bytes::from_static(b"\xff\xff not an AppError")),
            retryable: false,
        },
    )
    .await;

    assert_eq!(
        sealed,
        Ok(AttemptResult::Failed {
            detail: "the declared error cannot be read".to_owned(),
            detail_code: INVALID_RESPONSE.to_owned(),
        })
    );
    assert_eq!(rig.provider.asked(), 0);
}

#[tokio::test]
async fn an_empty_response_of_a_call_that_encrypts_is_sealed_and_opens_empty() {
    let rig = seal_rig();

    let sealed = seal_result(
        &rig.seal,
        &home(true),
        "call-1",
        AttemptResult::Ok {
            result: Bytes::new(),
        },
    )
    .await
    .expect("the empty response seals");
    let AttemptResult::Ok { result } = sealed else {
        panic!("a response stays a response: {sealed:?}");
    };

    assert_ne!(result, Bytes::new(), "an envelope is never empty");
    assert_eq!(
        open_response(&rig.seal, &home(true), "call-1", result).await,
        Ok(Bytes::new())
    );
}

#[tokio::test]
async fn a_response_a_call_kept_empty_is_no_envelope_and_opens_as_none() {
    let rig = seal_rig();

    assert_eq!(
        open_response(&rig.seal, &home(true), "call-1", Bytes::new()).await,
        Ok(Bytes::new())
    );
    assert_eq!(rig.provider.asked(), 0);
}

#[tokio::test]
async fn a_declared_error_with_an_empty_payload_is_sealed_and_opens_empty() {
    let rig = seal_rig();
    let error = AppError {
        r#type: "acme.orders.v1.OutOfStock".to_owned(),
        payload: Vec::new(),
        retryable: false,
        message: "none left".to_owned(),
    };

    let sealed = seal_result(
        &rig.seal,
        &home(true),
        "call-1",
        AttemptResult::AppError {
            err: AppErrorBlob(Bytes::from(error.encode_to_vec())),
            retryable: false,
        },
    )
    .await
    .expect("the declared error seals");
    let AttemptResult::AppError { err, .. } = sealed else {
        panic!("a declared error stays one: {sealed:?}");
    };
    let stored = err.app_error(false).expect("the blob is an AppError");

    assert_ne!(
        stored.payload,
        Vec::<u8>::new(),
        "an envelope is never empty"
    );
    let opened = open_outcome(
        &rig.seal,
        &home(true),
        "call-1",
        Outcome {
            app_error: Some(stored),
            ..Outcome::default()
        },
    )
    .await
    .expect("the stored payload opens");
    assert_eq!(opened.app_error, Some(error));
}
