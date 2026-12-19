//! Acceptance clause 2 of milestone M5: an op the HTTP listener does not expose is `404` there, told exactly
//! as an op nobody has is, and is served on the listener that exposes it.

use ostrel_contract_fixtures::forms_contract::Bookings;
use ostrel_e2e::node_config::{CLIENT_ID, CLIENT_SECRET};
use ostrel_e2e::raw_client::{RawClient, call_header};
use ostrel_gateway_proto::identifiers::CallId;
use prost::Message as _;

use crate::admission::header_frame;
use crate::http_support::{
    HoldingResponder, HttpAnswer, JSON, Request, Web, at, booking, booking_json, client_token,
    cluster_of_forms, web_url,
};
use crate::support::{Test, accepted_call_id};

const UNKNOWN_OP: &str = "acme.forms.v1.Bookings/Missing";

async fn post_to(
    url: &str,
    token: &str,
    op: &str,
) -> Result<HttpAnswer, Box<dyn std::error::Error>> {
    Request::post(&format!("{url}/v1/ops/{op}"))
        .bearer(token)
        .body(JSON, booking_json("b-1").into_bytes())
        .send()
        .await
}

/// What a caller can tell of the answer, with the op it named taken out of it.
fn told_of(answer: &HttpAnswer, op: &str) -> (u16, Option<String>, String) {
    (
        answer.status,
        answer.header("content-type").map(str::to_owned),
        String::from_utf8_lossy(&answer.body).replace(op, "<op>"),
    )
}

/// The mutation that fails it: the HTTP edge serves the op of another label, so `Audit` is answered `202`.
#[tokio::test(flavor = "multi_thread")]
async fn an_op_the_http_listener_does_not_expose_is_not_found_as_an_op_nobody_has_is_and_is_served_where_it_is_exposed()
-> Test {
    let cluster = cluster_of_forms(&Web::of_clients()).await?;
    let mut responder = HoldingResponder::serving(&cluster, &[Bookings::AUDIT], 1).await?;
    let url = web_url(&cluster)?;
    let token = client_token(&cluster).await?;
    let private = cluster
        .node(0)
        .listener_endpoint("private", "http")
        .ok_or("the node took no port for `private`")?;

    let unexposed = post_to(&url, &token, Bookings::AUDIT).await?;
    let unknown = post_to(&url, &token, UNKNOWN_OP).await?;
    let mut served = RawClient::connect(&private, CLIENT_ID, CLIENT_SECRET)
        .await?
        .invoke();
    served
        .send(header_frame(call_header(
            Bookings::AUDIT,
            booking("b-1").encode_to_vec(),
        )))
        .await?;
    let call_id = accepted_call_id(&mut served).await?;
    let invocation = responder.invocation().await?;
    let resource = Request::get(&format!("{url}/v1/calls/{call_id}"))
        .bearer(&token)
        .send()
        .await?;
    let nobody = CallId::generate();
    let no_call = Request::get(&format!("{url}/v1/calls/{nobody}"))
        .bearer(&token)
        .send()
        .await?;

    assert_eq!(unknown.status, 404, "{unknown:?}");
    assert_eq!(
        told_of(&unexposed, Bookings::AUDIT),
        told_of(&unknown, UNKNOWN_OP),
        "a caller tells an unexposed op from an unknown one by nothing but the op it named"
    );
    let body = unexposed.json()?;
    assert_eq!(
        (
            at(&body, "/outcome/code").as_str(),
            at(&body, "/outcome/rejectReason").as_str(),
        ),
        (Some("REJECTED"), Some("NOT_FOUND"))
    );
    assert_eq!(
        unexposed.header("content-type"),
        Some("application/problem+json")
    );
    assert_eq!(invocation.op, Bookings::AUDIT);
    assert_eq!(
        resource.status, 404,
        "the call of an unexposed op is not a resource of this listener: {resource:?}"
    );
    assert_eq!(
        told_of(&resource, &call_id.to_string()),
        told_of(&no_call, &nobody.to_string()),
        "and it is as the resource of a call nobody made"
    );
    Ok(())
}
