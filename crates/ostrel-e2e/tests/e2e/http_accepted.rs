//! Acceptance clause 3 of milestone M5: a call that outlasts `max_sync_wait` is answered `202` with a
//! `Location`, and the resource it names yields the result decoded in the revision the call ran under.

use ostrel_contract_fixtures::forms_contract::{self, Bookings};
use serde_json::json;

use crate::http_support::{
    HoldingResponder, JSON, Request, SERVED_OPS, Web, at, booking_json, client_token,
    cluster_of_forms, web_url,
};
use crate::support::Test;

/// The mutation that fails it: the edge decodes the result in the latest revision of the contract, which has
/// no `note`, so the document of the finished call has no `note` in its `result`. This is also what covers,
/// end to end, the decode of a result in the revision of its call, which `ostrel-core` proves alone.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_longer_than_max_sync_wait_is_answered_202_with_a_location_whose_resource_yields_the_result_in_the_revision_of_the_call()
-> Test {
    let cluster = cluster_of_forms(&Web::of_clients()).await?;
    let mut responder = HoldingResponder::serving(&cluster, &SERVED_OPS, 1).await?;
    let url = web_url(&cluster)?;
    let token = client_token(&cluster).await?;

    let accepted = Request::post(&format!("{url}/v1/ops/{}", Bookings::HOLD))
        .bearer(&token)
        .body(JSON, booking_json("b-1").into_bytes())
        .send()
        .await?;
    let invocation = responder.invocation().await?;
    let location = accepted
        .header("location")
        .ok_or("the 202 names no Location")?
        .to_owned();
    let running = Request::get(&format!("{url}{location}"))
        .bearer(&token)
        .send()
        .await?;
    let pushed = cluster
        .push_everywhere(
            0,
            forms_contract::PACKAGE,
            forms_contract::NEXT_DESCRIPTOR_SET,
        )
        .await?;
    responder
        .confirm(
            invocation.r#ref.as_ref().ok_or("no attempt")?,
            "b-1",
            "told in the first revision",
        )
        .await?;
    let finished = Request::get(&format!("{url}{location}"))
        .bearer(&token)
        .header("prefer", "wait=60")
        .send()
        .await?;

    assert_eq!(accepted.status, 202, "{accepted:?}");
    assert_eq!(location, format!("/v1/calls/{}", accepted.call_id()?));
    assert_eq!(accepted.header("preference-applied"), None);
    assert_eq!(accepted.json()?, json!({"callId": accepted.call_id()?}));
    assert_eq!(running.status, 200);
    assert_eq!(at(&running.json()?, "/state"), "RUNNING");
    assert_eq!(pushed.status, 200, "{:?}", pushed.body);
    assert_eq!(finished.status, 200, "{finished:?}");
    assert_eq!(finished.header("ostrel-outcome"), Some("OK"));
    let document = finished.json()?;
    assert_eq!(at(&document, "/state"), "COMPLETED");
    assert_eq!(
        at(&document, "/result"),
        &json!({"bookingId": "b-1", "note": "told in the first revision"}),
        "the result is told in the revision the call ran under, which has the note the latest has not"
    );
    Ok(())
}
