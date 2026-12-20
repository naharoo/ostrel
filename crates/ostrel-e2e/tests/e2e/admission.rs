//! The calls a node refuses before it admits them, one per rule of the admission pipeline that this release
//! enforces. Each is refused with its exact outcome, with no `Accepted` frame and no call id, and each leaves
//! nothing written: the nodes admitted and ended no call, and Redis holds no key of one.

use std::error::Error;
use std::time::Duration;

use ostrel_contract_fixtures::example_contract::Orders;
use ostrel_contract_fixtures::shipping_contract::{Shipments, pb as shipping};
use ostrel_e2e::cluster::{Cluster, ClusterOptions};
use ostrel_e2e::config_options::{Authz, ClientSpec, ConfigOptions, Limits};
use ostrel_e2e::node_config::{CLIENT_ID, Extra};
use ostrel_e2e::raw_client::{RawClient, call_header};
use ostrel_e2e::wait::GRACE;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    CallHeader, Executed as WireExecuted, InvokeClientFrame, InvokeServerFrame, Outcome,
    OutcomeCode as WireCode, RejectReason as WireReason, invoke_client_frame, invoke_server_frame,
};
use ostrel_sdk::Completion;
use prost::Message as _;
use tonic::Code;

use crate::support::{
    Test, cluster_serving_contracts, cluster_serving_shipping, cluster_serving_shipping_with,
    issue_call, options, written,
};

const CALL_TIMEOUT: Duration = ostrel_e2e::wait::CALL_TIMEOUT_NO_DELAY_REACHES;
const OTHER_CLIENT: &str = "e2e-other";

fn parcel(parcel_id: &str) -> Vec<u8> {
    shipping::Parcel {
        parcel_id: parcel_id.to_owned(),
    }
    .encode_to_vec()
}

pub(crate) fn header_frame(header: CallHeader) -> InvokeClientFrame {
    InvokeClientFrame {
        frame: Some(invoke_client_frame::Frame::Header(header)),
    }
}

/// The outcome the node ends `header`'s call with, which must be the only frame it writes besides keepalives,
/// and which must have written nothing: the nodes admitted and ended no call, and Redis holds no key of one.
pub(crate) async fn refused(
    cluster: &Cluster,
    raw: &RawClient,
    header: CallHeader,
) -> Result<Outcome, Box<dyn Error>> {
    let before = written(cluster).await?;
    let mut call = raw.invoke();
    call.send(header_frame(header)).await?;
    let frames: Vec<_> = call
        .collect_until(GRACE, |frame| {
            matches!(frame.frame, Some(invoke_server_frame::Frame::Final(_)))
        })
        .await?
        .into_iter()
        .filter_map(|frame: InvokeServerFrame| frame.frame)
        .filter(|frame| !matches!(frame, invoke_server_frame::Frame::Keepalive(_)))
        .collect();
    let [invoke_server_frame::Frame::Final(done)] = frames.as_slice() else {
        return Err(format!("the node answered {frames:?}").into());
    };
    let outcome = done
        .outcome
        .clone()
        .ok_or("the final frame has no outcome")?;
    assert_eq!(outcome.call_id, "", "{outcome:?}");
    assert!(done.payload.is_empty(), "{done:?}");
    assert_eq!(written(cluster).await?, before);
    Ok(outcome)
}

pub(crate) fn rejection(outcome: &Outcome) -> (WireCode, WireExecuted, WireReason, &str) {
    (
        outcome.code(),
        outcome.executed(),
        outcome.reject_reason(),
        &outcome.detail_code,
    )
}

fn duration(seconds: i64) -> prost_types::Duration {
    prost_types::Duration { seconds, nanos: 0 }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_that_was_admitted_counts_in_the_probe_that_shows_the_rejected_ones_leave_nothing()
-> Test {
    let cluster = cluster_serving_contracts(2).await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let before = written(&cluster).await?;

    let completion = caller.call(issue_call("o-1", CALL_TIMEOUT)?).await;

    assert!(
        matches!(completion, Completion::Response(_)),
        "{completion:?}"
    );
    let after = written(&cluster).await?;
    assert_eq!(after.admitted, before.admitted + 1.0);
    assert_eq!(after.ended, before.ended + 1.0);
    assert!(
        after.call_keys.len() > before.call_keys.len(),
        "{:?} then {:?}",
        before.call_keys,
        after.call_keys
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_with_a_token_the_node_cannot_verify_is_refused_unauthenticated_before_any_frame()
-> Test {
    let cluster = cluster_serving_shipping(2).await?;
    let before = written(&cluster).await?;
    let raw = RawClient::with_token(&cluster.node(0).data_endpoint(), "not-a-token")?;
    let mut call = raw.invoke();
    let status = call
        .refusal_after_sending(
            header_frame(call_header(Shipments::DISPATCH, parcel("p-1"))),
            GRACE,
        )
        .await?;
    assert_eq!(status.code(), Code::Unauthenticated, "{status:?}");
    assert_eq!(written(&cluster).await?, before);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_on_behalf_of_a_user_no_issuer_of_the_node_trusts_is_rejected_unauthenticated_and_nothing_is_written()
-> Test {
    let cluster = cluster_serving_shipping(2).await?;
    let raw = cluster.raw_client(0).await?;

    let outcome = refused(
        &cluster,
        &raw,
        CallHeader {
            on_behalf_of: "header.payload.signature".to_owned(),
            ..call_header(Shipments::DISPATCH, parcel("p-1"))
        },
    )
    .await?;

    assert_eq!(
        rejection(&outcome),
        (
            WireCode::Rejected,
            WireExecuted::No,
            WireReason::Unauthenticated,
            ""
        )
    );
    assert_eq!(outcome.detail, "the user token is not valid");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_on_behalf_of_a_user_on_a_listener_that_accepts_no_user_auth_is_told_so_before_its_token_is_read()
-> Test {
    let cluster = cluster_serving_shipping_with(ClusterOptions {
        extra: Extra {
            listener_accept_user_auth: Some(false),
            ..Extra::default()
        },
        ..options(2)
    })
    .await?;
    let raw = cluster.raw_client(0).await?;

    let outcome = refused(
        &cluster,
        &raw,
        CallHeader {
            on_behalf_of: "header.payload.signature".to_owned(),
            ..call_header(Shipments::DISPATCH, parcel("p-1"))
        },
    )
    .await?;

    assert_eq!(
        rejection(&outcome),
        (
            WireCode::Rejected,
            WireExecuted::No,
            WireReason::Unauthenticated,
            "USER_AUTH_NOT_ACCEPTED"
        )
    );
    assert_eq!(outcome.detail, "the listener does not accept user tokens");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_of_an_op_no_contract_declares_is_rejected_not_found_and_nothing_is_written() -> Test
{
    let cluster = cluster_serving_shipping(2).await?;
    let raw = cluster.raw_client(1).await?;

    let outcome = refused(
        &cluster,
        &raw,
        call_header("acme.shipping.v1.Shipments/Teleport", parcel("p-1")),
    )
    .await?;

    assert_eq!(
        rejection(&outcome),
        (
            WireCode::Rejected,
            WireExecuted::No,
            WireReason::NotFound,
            ""
        )
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_of_an_op_whose_contract_was_never_pushed_is_rejected_not_found_and_nothing_is_written()
-> Test {
    let cluster = cluster_serving_contracts(2).await?;
    let raw = cluster.raw_client(1).await?;

    let outcome = refused(
        &cluster,
        &raw,
        call_header(Shipments::DISPATCH, parcel("p-1")),
    )
    .await?;

    assert_eq!(
        rejection(&outcome),
        (
            WireCode::Rejected,
            WireExecuted::No,
            WireReason::NotFound,
            ""
        )
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_whose_required_idempotency_key_field_is_empty_is_rejected_invalid_argument_and_nothing_is_written()
-> Test {
    let cluster = cluster_serving_contracts(2).await?;
    let raw = cluster.raw_client(0).await?;

    let outcome = refused(&cluster, &raw, call_header(Orders::CREATE, Vec::new())).await?;

    assert_eq!(
        rejection(&outcome),
        (
            WireCode::Rejected,
            WireExecuted::No,
            WireReason::InvalidArgument,
            ""
        )
    );
    assert_eq!(
        outcome.detail,
        "the idempotency key field order_id is missing or empty"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_that_does_not_decode_is_rejected_invalid_argument_and_nothing_is_written() -> Test
{
    let cluster = cluster_serving_shipping(2).await?;
    let raw = cluster.raw_client(0).await?;

    let outcome = refused(
        &cluster,
        &raw,
        call_header(Shipments::DISPATCH, vec![0x00, 0x00, 0x00]),
    )
    .await?;

    assert_eq!(
        rejection(&outcome),
        (
            WireCode::Rejected,
            WireExecuted::No,
            WireReason::InvalidArgument,
            ""
        )
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_of_another_type_than_the_op_takes_is_rejected_invalid_argument_and_nothing_is_written()
-> Test {
    let cluster = cluster_serving_shipping(2).await?;
    let raw = cluster.raw_client(0).await?;

    let outcome = refused(
        &cluster,
        &raw,
        CallHeader {
            type_name: "acme.shipping.v1.Label".to_owned(),
            ..call_header(Shipments::DISPATCH, parcel("p-1"))
        },
    )
    .await?;

    assert_eq!(
        rejection(&outcome),
        (
            WireCode::Rejected,
            WireExecuted::No,
            WireReason::InvalidArgument,
            ""
        )
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_with_no_request_at_all_is_rejected_invalid_argument_and_nothing_is_written() -> Test
{
    let cluster = cluster_serving_shipping(2).await?;
    let raw = cluster.raw_client(0).await?;

    let outcome = refused(
        &cluster,
        &raw,
        CallHeader {
            payload: None,
            ..call_header(Shipments::DISPATCH, Vec::new())
        },
    )
    .await?;

    assert_eq!(
        rejection(&outcome),
        (
            WireCode::Rejected,
            WireExecuted::No,
            WireReason::InvalidArgument,
            ""
        )
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_over_the_payload_limit_is_rejected_payload_too_large_and_nothing_is_written()
-> Test {
    let cluster = cluster_serving_shipping_with(ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                limits: Limits {
                    max_request_bytes: Some(32),
                    max_response_bytes: None,
                },
                ..ConfigOptions::default()
            },
            ..Extra::default()
        },
        ..options(2)
    })
    .await?;
    let raw = cluster.raw_client(0).await?;
    let over = "x".repeat(31);
    assert_eq!(parcel(&over).len(), 33);

    let outcome = refused(
        &cluster,
        &raw,
        call_header(Shipments::DISPATCH, parcel(&over)),
    )
    .await?;

    assert_eq!(
        rejection(&outcome),
        (
            WireCode::Rejected,
            WireExecuted::No,
            WireReason::PayloadTooLarge,
            ""
        )
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_with_a_metadata_key_outside_the_allowed_prefixes_is_rejected_invalid_argument_and_nothing_is_written()
-> Test {
    let cluster = cluster_serving_shipping(2).await?;
    let raw = cluster.raw_client(0).await?;

    let outcome = refused(
        &cluster,
        &raw,
        CallHeader {
            metadata: [("tenant-hint".to_owned(), "a".to_owned())].into(),
            ..call_header(Shipments::DISPATCH, parcel("p-1"))
        },
    )
    .await?;

    assert_eq!(
        rejection(&outcome),
        (
            WireCode::Rejected,
            WireExecuted::No,
            WireReason::InvalidArgument,
            ""
        )
    );
    assert_eq!(
        outcome.detail,
        "metadata key `tenant-hint` does not start with an allowed prefix"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_with_a_metadata_key_the_gateway_reserves_is_rejected_invalid_argument_and_nothing_is_written()
-> Test {
    let cluster = cluster_serving_shipping(2).await?;
    let raw = cluster.raw_client(0).await?;

    let outcome = refused(
        &cluster,
        &raw,
        CallHeader {
            metadata: [("ostrel-trace".to_owned(), "a".to_owned())].into(),
            ..call_header(Shipments::DISPATCH, parcel("p-1"))
        },
    )
    .await?;

    assert_eq!(
        rejection(&outcome),
        (
            WireCode::Rejected,
            WireExecuted::No,
            WireReason::InvalidArgument,
            ""
        )
    );
    assert_eq!(
        outcome.detail,
        "metadata key `ostrel-trace` is reserved by Ostrel"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_caller_the_call_rule_does_not_name_is_rejected_permission_denied_without_the_clause_and_nothing_is_written()
-> Test {
    let cluster = cluster_serving_shipping_with(ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                clients: vec![
                    ConfigOptions::default().clients.remove(0),
                    ClientSpec::with_secret(OTHER_CLIENT, "other-secret")?,
                ],
                authz: Authz {
                    call: Authz::clients_only(&[CLIENT_ID]),
                    ..Authz::default()
                },
                ..ConfigOptions::default()
            },
            ..Extra::default()
        },
        ..options(2)
    })
    .await?;
    let raw = cluster.raw_client_as(1, OTHER_CLIENT).await?;

    let outcome = refused(
        &cluster,
        &raw,
        call_header(Shipments::DISPATCH, parcel("p-1")),
    )
    .await?;

    assert_eq!(
        rejection(&outcome),
        (
            WireCode::Rejected,
            WireExecuted::No,
            WireReason::PermissionDenied,
            ""
        )
    );
    assert_eq!(outcome.detail, "permission denied");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_deadline_that_is_no_time_or_already_past_is_rejected_invalid_argument_and_nothing_is_written()
-> Test {
    let cluster = cluster_serving_shipping(2).await?;
    let raw = cluster.raw_client(0).await?;

    for timeout in [duration(0), duration(-5)] {
        let outcome = refused(
            &cluster,
            &raw,
            CallHeader {
                timeout: Some(timeout),
                ..call_header(Shipments::DISPATCH, parcel("p-1"))
            },
        )
        .await?;

        assert_eq!(
            rejection(&outcome),
            (
                WireCode::Rejected,
                WireExecuted::No,
                WireReason::InvalidArgument,
                ""
            ),
            "{timeout:?}"
        );
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_negative_wait_for_a_responder_is_rejected_invalid_argument_and_nothing_is_written()
-> Test {
    let cluster = cluster_serving_shipping(2).await?;
    let raw = cluster.raw_client(0).await?;

    let outcome = refused(
        &cluster,
        &raw,
        CallHeader {
            wait_for_responder: Some(duration(-1)),
            ..call_header(Shipments::DISPATCH, parcel("p-1"))
        },
    )
    .await?;

    assert_eq!(
        rejection(&outcome),
        (
            WireCode::Rejected,
            WireExecuted::No,
            WireReason::InvalidArgument,
            ""
        )
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_target_group_that_is_no_group_name_is_rejected_invalid_argument_and_nothing_is_written()
-> Test {
    let cluster = cluster_serving_shipping(2).await?;
    let raw = cluster.raw_client(0).await?;

    let outcome = refused(
        &cluster,
        &raw,
        CallHeader {
            target_group: "Not A Group!".to_owned(),
            ..call_header(Shipments::ROUTE, parcel("p-1"))
        },
    )
    .await?;

    assert_eq!(
        rejection(&outcome),
        (
            WireCode::Rejected,
            WireExecuted::No,
            WireReason::InvalidArgument,
            ""
        )
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_timeout_longer_than_the_policy_allows_is_clamped_to_the_policy_and_accepted() -> Test {
    let cluster = cluster_serving_shipping(2).await?;
    let raw = cluster.raw_client(0).await?;
    let mut call = raw.invoke();

    call.send(header_frame(CallHeader {
        timeout: Some(duration(3600)),
        ..call_header(Shipments::DISPATCH, parcel("p-1"))
    }))
    .await?;
    let first = call
        .next(GRACE)
        .await?
        .and_then(|frame| frame.frame)
        .ok_or("the stream ended")?;

    let invoke_server_frame::Frame::Accepted(accepted) = first else {
        return Err(format!("the node answered {first:?}").into());
    };
    assert_eq!(accepted.effective_timeout, Some(duration(30)));
    assert_eq!(accepted.effective_wait_for_responder, Some(duration(0)));
    Ok(())
}
