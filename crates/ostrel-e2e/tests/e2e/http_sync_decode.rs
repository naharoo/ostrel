//! The synchronous answer of an HTTP call is told in the revision the call was admitted under, not in the latest
//! revision of its contract.

use ostrel_contract_fixtures::forms_contract::{self, Bookings};
use serde_json::json;

use crate::http_support::{
    HoldingResponder, JSON, Request, SERVED_OPS, Web, booking_json, client_token, cluster_of_forms,
    web_url,
};
use crate::support::Test;

/// The mutation that fails it: the root hands the edge the latest revision where it asks for the revision of the
/// op a call was admitted under, so the result has no `note`, which only the first revision has.
#[tokio::test(flavor = "multi_thread")]
async fn a_synchronous_answer_is_told_in_the_revision_its_call_was_admitted_under_though_a_newer_one_was_pushed_while_it_waited()
-> Test {
    let web = Web {
        sync_wait: "60s",
        ..Web::of_clients()
    };
    let cluster = cluster_of_forms(&web).await?;
    let mut responder = HoldingResponder::serving(&cluster, &SERVED_OPS, 1).await?;
    let url = web_url(&cluster)?;
    let token = client_token(&cluster).await?;

    let post = Request::post(&format!("{url}/v1/ops/{}", Bookings::HOLD))
        .bearer(&token)
        .body(JSON, booking_json("b-1").into_bytes())
        .send();
    let meanwhile = async {
        let invocation = responder.invocation().await?;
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
        Ok::<_, Box<dyn std::error::Error>>(pushed)
    };
    let (answered, pushed) = tokio::join!(post, meanwhile);
    let (answered, pushed) = (answered?, pushed?);

    assert_eq!(pushed.status, 200, "{:?}", pushed.body);
    assert_eq!(answered.status, 200, "{answered:?}");
    assert_eq!(answered.header("ostrel-outcome"), Some("OK"));
    assert_eq!(
        answered.json()?,
        json!({"bookingId": "b-1", "note": "told in the first revision"}),
        "the result is told in the revision the call ran under, which has the note the latest has not"
    );
    Ok(())
}
