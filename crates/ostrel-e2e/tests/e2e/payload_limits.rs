//! The size a request and a reply may have: a payload at the limit passes and one byte over it does not.

use std::time::Duration;

use ostrel_contract_fixtures::shipping_contract::pb as shipping;
use ostrel_e2e::cluster::ClusterOptions;
use ostrel_e2e::config_options::{ConfigOptions, Limits};
use ostrel_e2e::node_config::Extra;
use ostrel_e2e::warehouse::label_number;
use ostrel_sdk::{Completion, Executed, OutcomeCode, RejectReason};
use prost::Message as _;

use crate::support::{Test, cluster_serving_shipping_with, dispatch_call, failed, options};
use ostrel_e2e::wait::GRACE;

const CALL_TIMEOUT: Duration = ostrel_e2e::wait::CALL_TIMEOUT_NO_DELAY_REACHES;
/// The bytes the encoding of a parcel or a label adds to its text: the tag and the length.
const FIELD_OVERHEAD: usize = 2;

fn limited(limits: Limits) -> ClusterOptions {
    ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                limits,
                ..ConfigOptions::default()
            },
            ..Extra::default()
        },
        ..options(2)
    }
}

/// A parcel id that makes the request `bytes` long.
fn parcel_of_request_size(bytes: usize) -> String {
    "x".repeat(bytes - FIELD_OVERHEAD)
}

/// A parcel id that makes the label of its reply `bytes` long.
fn parcel_of_reply_size(bytes: usize) -> String {
    "x".repeat(bytes - FIELD_OVERHEAD - label_number("").len())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_of_exactly_the_payload_limit_is_served_and_one_byte_more_is_not() -> Test {
    let cluster = cluster_serving_shipping_with(limited(Limits {
        max_request_bytes: Some(32),
        max_response_bytes: None,
    }))
    .await?;
    let responder = cluster.shipping_responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let at_limit = parcel_of_request_size(32);
    let over = parcel_of_request_size(33);
    assert_eq!(
        shipping::Parcel {
            parcel_id: at_limit.clone()
        }
        .encoded_len(),
        32
    );

    let served = caller.call(dispatch_call(&at_limit, CALL_TIMEOUT)?).await;
    let refused = caller.call(dispatch_call(&over, CALL_TIMEOUT)?).await;

    let Completion::Response(payload) = served else {
        return Err(format!("the request at the limit ended {served:?}").into());
    };
    assert_eq!(
        shipping::Label::decode(payload.as_slice())?.number,
        label_number(&at_limit)
    );
    let refusal = failed(refused)?;
    assert_eq!(
        (
            refusal.code(),
            refusal.executed(),
            refusal.reject_reason(),
            refusal.detail_code()
        ),
        (
            OutcomeCode::Rejected,
            Executed::No,
            RejectReason::PayloadTooLarge,
            ""
        )
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reply_of_exactly_the_payload_limit_is_delivered_and_one_byte_more_ends_responder_failed()
-> Test {
    let cluster = cluster_serving_shipping_with(limited(Limits {
        max_request_bytes: None,
        max_response_bytes: Some(24),
    }))
    .await?;
    let responder = cluster.shipping_responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let at_limit = parcel_of_reply_size(24);
    let over = parcel_of_reply_size(25);

    let delivered = caller.call(dispatch_call(&at_limit, CALL_TIMEOUT)?).await;
    let oversized = caller.call(dispatch_call(&over, CALL_TIMEOUT)?).await;

    let Completion::Response(payload) = delivered else {
        return Err(format!("the reply at the limit ended {delivered:?}").into());
    };
    assert_eq!(payload.len(), 24);
    let failure = failed(oversized)?;
    assert_eq!(
        (failure.code(), failure.executed(), failure.detail_code()),
        (
            OutcomeCode::ResponderFailed,
            Executed::Unknown,
            "INVALID_RESPONSE"
        )
    );
    assert_eq!(
        failure.detail(),
        "payload is 25 bytes, over the limit of 24 bytes"
    );
    Ok(())
}
