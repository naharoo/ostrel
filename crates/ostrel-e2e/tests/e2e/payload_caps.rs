//! A payload at each cap is carried over gRPC by the SDK: a request of exactly the largest the
//! cluster allows reaches a Rust Responder whole, and a reply of exactly the largest comes back whole, each in one
//! message that the listener's `max_message_bytes` (32 MiB) holds beside the framing, the sealed-payload envelope
//! and the names of the op, and that the SDK decodes under its own limit (32 MiB). One byte over either cap is
//! still refused as before. A listener at the smallest message the config allows carries the same payloads beside
//! every bounded field of a call, each at its bound.

use std::sync::Arc;
use std::time::Duration;

use ostrel_config::{MetadataConfig, least_message_bytes};
use ostrel_contract_fixtures::passport_contract::{Passports, pb as passports};
use ostrel_contract_fixtures::shipping_contract::{
    Shipments, ShipmentsDispatchError, ShipmentsHandler, ShipmentsRouteError, ShipmentsSortError,
    ShipmentsWeighError, pb as shipping,
};
use ostrel_e2e::cluster::ClusterOptions;
use ostrel_e2e::config_options::{ConfigOptions, Limits};
use ostrel_e2e::issuer::Issuer;
use ostrel_e2e::node_config::Extra;
use ostrel_e2e::raw_client::RawClient;
use ostrel_e2e::wait::{GRACE, bounded};
use ostrel_gateway_proto::frame_bounds::{
    MAX_BAGGAGE_BYTES, MAX_IDEMPOTENCY_KEY_BYTES, MAX_TENANT_BYTES, MAX_TRACEPARENT_BYTES,
    MAX_TRACESTATE_BYTES, MAX_USER_TOKEN_BYTES,
};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    OutcomeCode as WireCode, TraceContext, session_server_frame,
};
use ostrel_sdk::{Client, Completion, Ctx, Executed, HandlerError, OutcomeCode, RejectReason};
use prost::Message as _;
use tokio::sync::oneshot;

use crate::admission::header_frame;
use crate::session::{Answer, grant_credits, next_frame, open, register};
use crate::support::{
    Test, accepted_call_id, cluster_serving_shipping_with, dispatch_call, failed, final_of, options,
};
use crate::user_support::{Users, claims, cluster_of_users, passports_registration, with_claim};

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

/// The smallest `max_message_bytes` the config accepts for caps of [`CAP`] and the default custom metadata bounds.
fn floor() -> u64 {
    least_message_bytes(CAP as u64, &MetadataConfig::default())
}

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
    at_the_caps_through(at_the_caps(Some(floor()), false)?).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_and_a_reply_of_exactly_the_cap_are_carried_through_a_listener_at_the_floor_when_payloads_are_sealed_at_rest()
-> Test {
    at_the_caps_through(at_the_caps(Some(floor()), true)?).await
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

/// A user token of the identity provider that is as long as the bound of a user token lets it be, naming a user
/// whose subject is long and whose tenant is as long as a tenant may be.
fn user_token_at_its_bound(
    idp: &Issuer,
    subject: &str,
    tenant: &str,
) -> Result<String, Box<dyn std::error::Error>> {
    let token_with = |padding: usize| -> Result<String, Box<dyn std::error::Error>> {
        let claims = with_claim(
            claims(idp, subject, Some(tenant))?,
            "padding",
            serde_json::json!("p".repeat(padding)),
        );
        Ok(idp.mint(&claims)?)
    };
    let (mut fits, mut over) = (0, MAX_USER_TOKEN_BYTES);
    while over - fits > 1 {
        let middle = fits + (over - fits) / 2;
        if token_with(middle)?.len() <= MAX_USER_TOKEN_BYTES {
            fits = middle;
        } else {
            over = middle;
        }
    }
    let token = token_with(fits)?;
    assert!(
        MAX_USER_TOKEN_BYTES - token.len() < 4,
        "the token is as long as its bound allows, within one base64 group: {} of {MAX_USER_TOKEN_BYTES}",
        token.len()
    );
    Ok(token)
}

/// `visit_id` of the Visit that makes it exactly `total` encoded bytes.
fn visit_of_encoded_len(total: usize) -> String {
    let mut text = total.saturating_sub(5);
    loop {
        let have = passports::Visit {
            visit_id: "x".repeat(text),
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

fn pass_of_encoded_len(total: usize) -> String {
    let mut text = total.saturating_sub(5);
    loop {
        let have = passports::Pass {
            visit_id: "x".repeat(text),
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

fn metadata_at_its_bound()
-> Result<std::collections::HashMap<String, String>, Box<dyn std::error::Error>> {
    let config = MetadataConfig::default();
    let entries = config.max_entries as usize;
    let total = usize::try_from(config.max_total_bytes.bytes())?;
    let key = |index: usize| format!("x-ostrel-meta-{index:02}");
    let mut metadata: std::collections::HashMap<String, String> = (0..entries)
        .map(|index| (key(index), "v".repeat(total / entries - key(index).len())))
        .collect();
    let used: usize = metadata.iter().map(|(k, v)| k.len() + v.len()).sum();
    if let Some(first) = metadata.get_mut(&key(0)) {
        first.push_str(&"v".repeat(total - used));
    }
    Ok(metadata)
}

fn trace_at_its_bound() -> TraceContext {
    let traceparent = format!("00-{}-{}-01", "ab".repeat(16), "cd".repeat(8));
    assert_eq!(traceparent.len(), MAX_TRACEPARENT_BYTES);
    TraceContext {
        traceparent,
        tracestate: format!(
            "vendor={}",
            "s".repeat(MAX_TRACESTATE_BYTES - "vendor=".len())
        ),
        baggage: format!("bag={}", "b".repeat(MAX_BAGGAGE_BYTES - "bag=".len())),
    }
}

/// A request at the cap, from a caller whose every bounded field is at its bound, reaches a Responder whole through
/// a listener at the smallest message the config allows, and the reply at the cap comes back whole.
async fn every_bounded_field_at_its_bound_beside_a_payload_at_the_cap(encrypt: bool) -> Test {
    let idp = Issuer::start().await?;
    let sections = if encrypt {
        vec![crate::m7_acceptance::crypto_section(
            &crate::m7_acceptance::key_file("payload-caps-fields")?,
        )]
    } else {
        Vec::new()
    };
    let cluster = cluster_of_users(Users {
        nodes: 2,
        extra: Extra {
            options: ConfigOptions {
                limits: Limits {
                    max_request_bytes: Some(CAP as u64),
                    max_response_bytes: Some(CAP as u64),
                },
                encrypt_payloads: encrypt,
                ..ConfigOptions::default()
            },
            listener_max_message_bytes: Some(floor()),
            sections,
            ..Extra::default()
        },
        ..Users::of(&idp)
    })
    .await?;
    let mut session = open(&cluster.raw_client(1).await?).await?;
    let Answer::Registered(registered) =
        register(&mut session, passports_registration("pass", "pass", 1)).await?
    else {
        return Err("the registration was refused".into());
    };
    grant_credits(&mut session, &registered.reg_id, 1).await?;

    let subject = "s".repeat(3000);
    let tenant = "t".repeat(MAX_TENANT_BYTES);
    let token = user_token_at_its_bound(&idp, &subject, &tenant)?;
    let metadata = metadata_at_its_bound()?;
    let trace = trace_at_its_bound();
    let key = "k".repeat(MAX_IDEMPOTENCY_KEY_BYTES);
    let header = ostrel_gateway_proto::ostrel::gateway::v1::CallHeader {
        on_behalf_of: token,
        idempotency_key: key.clone(),
        metadata: metadata.clone(),
        trace: Some(trace.clone()),
        timeout: Some(prost_types::Duration::try_from(CALL_TIMEOUT)?),
        ..ostrel_e2e::raw_client::call_header(
            Passports::STAMP,
            passports::Visit {
                visit_id: visit_of_encoded_len(CAP),
            }
            .encode_to_vec(),
        )
    };
    let caller = RawClient::without_credentials(&cluster.node(0).data_endpoint())?;
    let mut call = caller.invoke();
    call.send(header_frame(header)).await?;
    accepted_call_id(&mut call).await?;

    let session_server_frame::Frame::Invocation(invocation) = next_frame(&mut session).await?
    else {
        return Err("the session was given no invocation".into());
    };
    assert_eq!(
        invocation.payload.as_ref().map(Vec::len),
        Some(CAP),
        "the Responder was given the whole request"
    );
    assert_eq!(invocation.idempotency_key, key);
    assert_eq!(invocation.metadata, metadata);
    assert_eq!(invocation.tenant, tenant);
    assert_eq!(
        invocation.user.as_ref().map(|user| user.id.as_str()),
        Some(subject.as_str())
    );
    let handed = invocation.trace.as_ref().ok_or("no trace context")?;
    assert_eq!(
        (&handed.tracestate, &handed.baggage),
        (&trace.tracestate, &trace.baggage)
    );
    session
        .send(crate::user_support::pass_result(
            invocation.r#ref.as_ref().ok_or("no attempt")?,
            &pass_of_encoded_len(CAP),
        ))
        .await?;
    let done = final_of(&mut call).await?;

    let outcome = done.outcome.ok_or("the call has no outcome")?;
    assert_eq!(outcome.code(), WireCode::Ok, "{outcome:?}");
    assert_eq!(
        done.payload.len(),
        CAP,
        "the caller was given the whole reply"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_and_a_reply_of_exactly_the_cap_are_carried_beside_every_bounded_field_at_its_bound_through_a_listener_at_the_floor()
-> Test {
    Box::pin(every_bounded_field_at_its_bound_beside_a_payload_at_the_cap(false)).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_and_a_reply_of_exactly_the_cap_are_carried_beside_every_bounded_field_at_its_bound_through_a_listener_at_the_floor_when_payloads_are_sealed_at_rest()
-> Test {
    Box::pin(every_bounded_field_at_its_bound_beside_a_payload_at_the_cap(true)).await
}
