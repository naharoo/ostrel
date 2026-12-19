//! What a caller is told when a handler does not answer: with an error its op declares, with one it does not,
//! with bytes that are no reply, or by panicking.

use std::time::Duration;

use ostrel_contract_fixtures::shipping_contract::pb as shipping;
use ostrel_e2e::cluster::Cluster;
use ostrel_e2e::responder_process::ResponderProcess;
use ostrel_e2e::wait::GRACE;
use ostrel_e2e::warehouse::{Behaviour, CARRIER, label_number};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    CallState as WireState, CallStatus, Executed as WireExecuted, OutcomeCode as WireCode,
};
use ostrel_sdk::{Client, Completion, Executed, OutcomeCode};
use prost::Message as _;

use crate::support::{
    Test, accepted, cluster_serving_shipping, dispatch_call, failed, outcome_of, recorded, triple,
};

const CALL_TIMEOUT: Duration = ostrel_e2e::wait::CALL_TIMEOUT_NO_DELAY_REACHES;

/// A cluster of three nodes with a shipping responder on the second and a caller on the first.
struct Shipping {
    cluster: Cluster,
    responder: ResponderProcess,
    caller: Client,
}

async fn shipping_cluster() -> Result<Shipping, Box<dyn std::error::Error>> {
    let cluster = cluster_serving_shipping(3).await?;
    let responder = cluster.shipping_responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    Ok(Shipping {
        cluster,
        responder,
        caller,
    })
}

impl Shipping {
    /// Dispatches the parcel, and answers how the call ended for its caller and what `GetCall` says of it
    /// through another node.
    async fn dispatched(
        &self,
        parcel: &str,
    ) -> Result<(Completion, CallStatus), Box<dyn std::error::Error>> {
        let handle = accepted(&self.caller, dispatch_call(parcel, CALL_TIMEOUT)?).await?;
        let call_id = handle.call_id();
        let completion = handle.result().await;
        let status = recorded(&self.cluster, 2, call_id).await?;
        Ok((completion, status))
    }

    /// Asserts that the responder answers the next parcel with its label, which a responder that fell over
    /// with the last one would not.
    async fn serves_the_next_parcel(&self) -> Test {
        let (completion, _status) = self.dispatched("p-next").await?;
        let Completion::Response(payload) = completion else {
            return Err(format!("the next parcel ended {completion:?}").into());
        };
        assert_eq!(
            shipping::Label::decode(payload.as_slice())?.number,
            label_number("p-next")
        );
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_handler_that_fails_with_the_error_its_op_declares_ends_app_error_with_that_error_and_keeps_serving()
-> Test {
    let shipping_cluster = shipping_cluster().await?;
    let parcel = Behaviour::DeclaredError.order_id("p-declared");

    let (completion, status) = shipping_cluster.dispatched(&parcel).await?;

    let Completion::Declared(error) = &completion else {
        return Err(format!("the call ended {completion:?}").into());
    };
    assert_eq!(error.type_name(), "acme.shipping.v1.CarrierUnavailable");
    assert_eq!(
        shipping::CarrierUnavailable::decode(error.payload())?.carrier,
        CARRIER
    );
    assert!(!error.is_retryable());
    assert_eq!(status.state(), WireState::Completed);
    let outcome = outcome_of(&status)?;
    assert_eq!(triple(outcome), (WireCode::AppError, WireExecuted::Yes, ""));
    let recorded_error = outcome
        .app_error
        .as_ref()
        .ok_or("the recorded outcome carries no error")?;
    assert_eq!(recorded_error.r#type, "acme.shipping.v1.CarrierUnavailable");
    assert_eq!(
        shipping::CarrierUnavailable::decode(recorded_error.payload.as_slice())?.carrier,
        CARRIER
    );
    shipping_cluster.serves_the_next_parcel().await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_handler_that_fails_with_an_error_type_its_op_does_not_declare_ends_responder_failed_undeclared_error_and_keeps_serving()
-> Test {
    let shipping_cluster = shipping_cluster().await?;
    let parcel = Behaviour::UndeclaredError.order_id("p-undeclared");

    let (completion, status) = shipping_cluster.dispatched(&parcel).await?;

    let failure = failed(completion)?;
    assert_eq!(
        (failure.code(), failure.executed(), failure.detail_code()),
        (
            OutcomeCode::ResponderFailed,
            Executed::Unknown,
            "UNDECLARED_ERROR"
        )
    );
    assert_eq!(status.state(), WireState::Completed);
    assert_eq!(
        triple(outcome_of(&status)?),
        (
            WireCode::ResponderFailed,
            WireExecuted::Unknown,
            "UNDECLARED_ERROR"
        )
    );
    shipping_cluster.serves_the_next_parcel().await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_handler_that_fails_with_an_error_it_cannot_name_ends_responder_failed_undeclared_error_and_keeps_serving()
-> Test {
    let shipping_cluster = shipping_cluster().await?;
    let parcel = Behaviour::Fail.order_id("p-fail");

    let (completion, status) = shipping_cluster.dispatched(&parcel).await?;

    let failure = failed(completion)?;
    assert_eq!(
        (failure.code(), failure.executed(), failure.detail_code()),
        (
            OutcomeCode::ResponderFailed,
            Executed::Unknown,
            "UNDECLARED_ERROR"
        )
    );
    assert!(
        !failure.detail().contains(&parcel),
        "the detail repeats what the handler said: {}",
        failure.detail()
    );
    assert_eq!(
        triple(outcome_of(&status)?),
        (
            WireCode::ResponderFailed,
            WireExecuted::Unknown,
            "UNDECLARED_ERROR"
        )
    );
    shipping_cluster.serves_the_next_parcel().await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_handler_whose_reply_does_not_decode_ends_responder_failed_invalid_response_and_keeps_serving()
-> Test {
    let shipping_cluster = shipping_cluster().await?;
    let parcel = Behaviour::UndecodableReply.order_id("p-bytes");

    let (completion, status) = shipping_cluster.dispatched(&parcel).await?;

    let failure = failed(completion)?;
    assert_eq!(
        (failure.code(), failure.executed(), failure.detail_code()),
        (
            OutcomeCode::ResponderFailed,
            Executed::Unknown,
            "INVALID_RESPONSE"
        )
    );
    assert_eq!(
        triple(outcome_of(&status)?),
        (
            WireCode::ResponderFailed,
            WireExecuted::Unknown,
            "INVALID_RESPONSE"
        )
    );
    shipping_cluster.serves_the_next_parcel().await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_handler_that_panics_ends_responder_failed_without_its_message_and_keeps_serving() -> Test
{
    const MARKER: &str = "marker-of-a-panic-no-caller-may-read";
    let shipping_cluster = shipping_cluster().await?;
    let parcel = Behaviour::Panic(MARKER.to_owned()).order_id("p-panic");

    let (completion, status) = shipping_cluster.dispatched(&parcel).await?;

    let failure = failed(completion)?;
    assert_eq!(
        (failure.code(), failure.executed(), failure.detail_code()),
        (OutcomeCode::ResponderFailed, Executed::Unknown, "")
    );
    let outcome = outcome_of(&status)?;
    assert_eq!(
        triple(outcome),
        (WireCode::ResponderFailed, WireExecuted::Unknown, "")
    );
    assert!(
        !failure.detail().contains(MARKER) && !outcome.detail.contains(MARKER),
        "the panic message reached a caller: {} / {}",
        failure.detail(),
        outcome.detail
    );
    shipping_cluster
        .responder
        .event("the handler starting", &format!("started {parcel}"), GRACE)
        .await?;
    shipping_cluster.serves_the_next_parcel().await
}
