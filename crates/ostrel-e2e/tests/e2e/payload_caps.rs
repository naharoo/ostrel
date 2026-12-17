//! A payload at each cap is carried over gRPC by the SDK (M7c, decision 33): a request of exactly the largest the
//! cluster allows reaches a Rust Responder whole, and a reply of exactly the largest comes back whole, each in one
//! message that the listener's `max_message_bytes` (32 MiB) holds beside the framing, the sealed-payload envelope
//! and the names of the op, and that the SDK decodes under its own limit (32 MiB). One byte over either cap is
//! still refused as before.

use std::sync::Arc;
use std::time::Duration;

use ostrel_e2e::cluster::ClusterOptions;
use ostrel_e2e::config_options::{ConfigOptions, Limits};
use ostrel_e2e::node_config::Extra;
use ostrel_e2e::wait::{GRACE, bounded};
use ostrel_sdk::{Client, Completion, Ctx, Executed, HandlerError, OutcomeCode, RejectReason};
use ostrel_testkit::shipping_contract::{
    Shipments, ShipmentsDispatchError, ShipmentsHandler, ShipmentsRouteError, ShipmentsSortError,
    ShipmentsWeighError, pb as shipping,
};
use prost::Message as _;
use tokio::sync::oneshot;

use crate::support::{Test, cluster_serving_shipping_with, dispatch_call, failed, options};

/// The largest request and the largest response a cluster allows: the hard cap of the config.
const CAP: usize = 16 * 1024 * 1024;
/// How long a call of this size may take, which the transfer through Redis and two hops needs room for.
const CALL_TIMEOUT: Duration = ostrel_e2e::wait::CALL_TIMEOUT_NO_DELAY_REACHES;

/// What the parcel id tells the Responder to answer: `reply:<n>` a label of exactly `n` encoded bytes, any other a
/// label naming how many bytes of parcel it was given.
struct Sizing;

fn label_of_encoded_len(total: usize) -> shipping::Label {
    let mut text = total.saturating_sub(5);
    loop {
        let label = shipping::Label {
            number: "z".repeat(text),
        };
        let have = label.encoded_len();
        if have == total {
            return label;
        }
        text = if have > total {
            text - (have - total)
        } else {
            text + (total - have)
        };
    }
}

impl ShipmentsHandler for Sizing {
    #[expect(
        clippy::unused_async_trait_impl,
        reason = "the handler of the trait is async and this one awaits nothing"
    )]
    async fn dispatch(
        &self,
        _ctx: Ctx,
        request: shipping::Parcel,
    ) -> Result<shipping::Label, HandlerError<ShipmentsDispatchError>> {
        Ok(match request.parcel_id.strip_prefix("reply:") {
            Some(size) => label_of_encoded_len(size.parse().unwrap_or(0)),
            None => shipping::Label {
                number: format!("got {} bytes", request.encoded_len()),
            },
        })
    }

    #[expect(
        clippy::unused_async_trait_impl,
        reason = "the handler of the trait is async and this one awaits nothing"
    )]
    async fn route(
        &self,
        _ctx: Ctx,
        _request: shipping::Parcel,
    ) -> Result<shipping::Label, HandlerError<ShipmentsRouteError>> {
        Ok(shipping::Label::default())
    }

    #[expect(
        clippy::unused_async_trait_impl,
        reason = "the handler of the trait is async and this one awaits nothing"
    )]
    async fn weigh(
        &self,
        _ctx: Ctx,
        _request: shipping::Parcel,
    ) -> Result<shipping::Label, HandlerError<ShipmentsWeighError>> {
        Ok(shipping::Label::default())
    }

    #[expect(
        clippy::unused_async_trait_impl,
        reason = "the handler of the trait is async and this one awaits nothing"
    )]
    async fn sort(
        &self,
        _ctx: Ctx,
        _request: shipping::Parcel,
    ) -> Result<shipping::Label, HandlerError<ShipmentsSortError>> {
        Ok(shipping::Label::default())
    }
}

/// A parcel id that makes the request exactly `total` encoded bytes.
fn parcel_of_encoded_len(total: usize) -> String {
    let mut text = total.saturating_sub(5);
    loop {
        let have = shipping::Parcel {
            parcel_id: "x".repeat(text),
        }
        .encoded_len();
        if have == total {
            return "x".repeat(text);
        }
        text = if have > total {
            text - (have - total)
        } else {
            text + (total - have)
        };
    }
}

/// The smallest `max_message_bytes` the config accepts for caps of [`CAP`]: the framing, a sealed payload's envelope
/// and the names of an op beside the payload.
const FLOOR: u64 = CAP as u64 + 17 + 286 + 2048;

fn at_the_caps(
    largest_message: Option<u64>,
    encrypt_payloads: bool,
) -> Result<ClusterOptions, Box<dyn std::error::Error>> {
    let sections = if encrypt_payloads {
        vec![crate::m7_acceptance::crypto_section(
            &crate::m7_acceptance::key_file("payload-caps")?,
        )]
    } else {
        Vec::new()
    };
    Ok(ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                limits: Limits {
                    max_request_bytes: Some(CAP as u64),
                    max_response_bytes: Some(CAP as u64),
                },
                encrypt_payloads,
                ..ConfigOptions::default()
            },
            listener_max_message_bytes: largest_message,
            sections,
            ..Extra::default()
        },
        ..options(2)
    })
}

/// An SDK Responder of `Shipments/Dispatch` in this process, which answers as [`Sizing`] says.
async fn sizing_responder(
    client: &Client,
) -> Result<(oneshot::Sender<()>, tokio::task::JoinHandle<()>), Box<dyn std::error::Error>> {
    let mut serving = client
        .serve(Sizing.handlers()?)
        .only(&[Shipments::DISPATCH])
        .group("warehouse")
        .capacity(2)
        .drain_timeout(Duration::from_secs(3));
    let ready = serving.ready();
    let (stop, stopped) = oneshot::channel();
    let task = tokio::spawn(async move {
        drop(
            serving
                .run_until(async move {
                    drop(stopped.await);
                })
                .await,
        );
    });
    bounded("the responder being registered", GRACE, ready.wait()).await??;
    Ok((stop, task))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_and_a_reply_of_exactly_the_cap_are_carried_over_grpc_by_the_sdk_and_one_byte_over_either_is_refused()
-> Test {
    at_the_caps_through(at_the_caps(None, false)?).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_and_a_reply_of_exactly_the_cap_are_carried_through_a_listener_at_the_smallest_message_the_config_allows()
-> Test {
    at_the_caps_through(at_the_caps(Some(FLOOR), false)?).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_and_a_reply_of_exactly_the_cap_are_carried_through_a_listener_at_the_floor_when_payloads_are_sealed_at_rest()
-> Test {
    at_the_caps_through(at_the_caps(Some(FLOOR), true)?).await
}

async fn at_the_caps_through(options: ClusterOptions) -> Test {
    let cluster = cluster_serving_shipping_with(options).await?;
    let serving_client = cluster.client(1).await?;
    let (stop, task) = sizing_responder(&serving_client).await?;
    let caller = Arc::new(cluster.client(0).await?);

    let request_at_the_cap = parcel_of_encoded_len(CAP);
    let answered = caller
        .call(dispatch_call(&request_at_the_cap, CALL_TIMEOUT)?)
        .await;
    let Completion::Response(payload) = answered else {
        return Err(format!("the request at the cap ended {answered:?}").into());
    };
    assert_eq!(
        shipping::Label::decode(payload.as_slice())?.number,
        format!("got {CAP} bytes"),
        "the Responder was given the whole request"
    );

    let reply_at_the_cap = caller
        .call(dispatch_call(&format!("reply:{CAP}"), CALL_TIMEOUT)?)
        .await;
    let Completion::Response(payload) = reply_at_the_cap else {
        return Err(format!("the reply at the cap ended {reply_at_the_cap:?}").into());
    };
    assert_eq!(payload.len(), CAP, "the caller was given the whole reply");

    let request_over = caller
        .call(dispatch_call(
            &parcel_of_encoded_len(CAP + 1),
            CALL_TIMEOUT,
        )?)
        .await;
    let refusal = failed(request_over)?;
    assert_eq!(
        (refusal.code(), refusal.executed(), refusal.reject_reason()),
        (
            OutcomeCode::Rejected,
            Executed::No,
            RejectReason::PayloadTooLarge
        )
    );
    let reply_over = caller
        .call(dispatch_call(&format!("reply:{}", CAP + 1), CALL_TIMEOUT)?)
        .await;
    let failure = failed(reply_over)?;
    assert_eq!(
        (failure.code(), failure.detail_code()),
        (OutcomeCode::ResponderFailed, "INVALID_RESPONSE")
    );

    stop.send(()).map_err(|_gone| "the responder had stopped")?;
    bounded("the responder draining", GRACE, task).await??;
    Ok(())
}
